# Findings

What we measured before we wrote one line of the product. Each finding has a status:

- **PROVEN**: checked by a run or by reading source. The command or file is given.
- **REFUTED**: we believed it, we checked it, it is false.
- **SECOND-HAND**: a vendor says it. We did not check it.
- **OPEN**: not checked. Do not build on it.

Date of runs: 2026-11-15 (10 engines). Round 3, 5 more engines (ParadeDB, Elasticsearch, Apache Doris, GreptimeDB, OpenObserve): 2026-11-28, same machine, same data, same checks (F14). Machine: Apple M5, 10 cores, 24 GB RAM (an earlier version of this file said 32), macOS. Docker Desktop VM: 8.3 GB RAM.

> **Names (2026-11-29).** The Rust crate `magpie-core` is now `magpiedb`, the Node package `@magpie/node` is now `magpiedb`, and the Python package (first `magpie-traces`) is now `magpiedb`. The sections below keep the names of their day; in their commands read `-p magpiedb` for `-p magpie-core`.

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
7. Magpie itself (F15 to F20), on one laptop with every answer checked: 3.9 M spans of 25 KB (98 GB) load at 173 MB/s and a phrase search takes 0.09 ms; on 100 M spans, "newest 50 traces that contain a word" takes 22 ms and "tokens per model, 7 days" 0.16 ms. With the write log on, no acknowledged write was lost in 120 `kill -9` runs of the final code. Memory stays flat over 30 minutes. Real prompt data behaves like the synthetic data (F19). On S3, only a prototype on local MinIO exists (F20).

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

## F18. M2.5: summaries in their own index, joins on trace numbers, saved sums, one drive flush per commit point

**Status: PROVEN** (`crates/core`, `results/magpie-*.json`, `results/scale-100m-1k-m25.json`, `results/scale-bt-25k-m25.json`, `results/stress-crash-m25-*.json`; rerun: `bench/magpie/run.sh <profile> <variant> [live]`, `bench/scale`, `magpie-stress crash`). Date: 2026-11-29. Timed runs on a quiet machine, one at a time. "Before" = commit `4aacb74` (end of M2) on the same machine and data.

> **All timed runs of F18 to F20 ran on battery power.** The laptop was unplugged at 21:24 the evening before (`pmset -g log`) and was at 1% at the end. The CPU was slower: the scale generator, same code, ran 657 to 673 MB/s on one core, against 1,014 MB/s in the F16 run. Comparisons that ran back to back in this section (old and new code, the thread rule, the 10 M loads) are fair. Comparisons with older result files mix AC and battery: where the new code is faster, the gain is not made bigger by this; where it is slower (the 100 M load against F16), the battery may be the cause. `results/scale-100m-1k-m25b.json` ran at 1 to 5% battery: its times are not valid (its answers are). Re-measure on AC power.
>
> **Correction (F21):** on AC power the same runs were not faster, so the battery did not cause the slower 100 M load. The cause was in the code: the store's own commits came five times too often (F21, D22).

**What was built** (schema version 3: stores of version 2 are refused, rebuild them).

1. **Summaries, scores and saved sums in a second index** (`<store>/traces/`, ANU-10). Replacing a summary left a deleted document in a span segment, and a Tantivy merge must decompress and compress again all the text of a segment that has one; with no deleted document it copies the compressed blocks. First test (heavy data, bulk load, one writer thread; 4 helper agents had just started on the machine, load average 1.8, so a hint only): 79.0 s as it was, 60.9 s with summaries but without deleting old ones (wrong answers, to measure), 55.9 s with no summaries at all. So the deletes were the cost.
   - The two indexes commit one after the other: `traces/` first, then the spans. The `traces/` commit holds a commit record: the traces, scores and saved-sum rows it changed, and the old versions of the scores it replaced or deleted. If the process stops between the two commits, `open` takes that commit back in `traces/` and commits `traces/` alone, so both hold the same commit; then the write log (if on) applies the lost commit again.
2. **Trace numbers** (ANU-11). The writer gives every trace a number (`trace_num`) and puts it on every span and on the summary. "Traces that have a span with word W" now reads the number of each matching span from a column into a bit set and filters summaries by it. Before, it read each span's trace id as a string and looked each id up again (695 ms on 100 M spans, F16).
3. **Saved sums** (ANU-12): one row per (hour, kind, model) in `traces/`, with the span count and exact 128-bit sums of input tokens, output tokens, cost and duration. Each commit adds the spans it writes and takes away the spans it replaces or deletes. `aggregate` reads the rows for the whole hours of the time range and the spans only for the rest (at most two pieces shorter than an hour), when the filter is on kind, model and time only and the grouping is none, kind, model or whole hours. Anything else (a text filter, a user, ...) still visits every matching span.
4. **One drive flush per commit point** (`crates/core/src/dir.rs`). Tantivy's folder type makes each new file durable on its own: on macOS a full drive flush (`F_FULLFSYNC`) per segment file and per change of its file list, about 20 per commit. After item 1 a commit wrote two indexes, and live commits doubled: about 300 ms, against 165 ms before. Measured with a timing patch (not kept): our own work in a commit was 2 to 3 ms; the rest was the two Tantivy commits, about 130 ms to prepare each and 30 to 50 ms to write each `meta.json`. The new folder type writes each file with a plain `fsync` and flushes the drive where the commit needs it: before `meta.json` (Tantivy calls `sync_directory` there), on `meta.json`, and after its rename. A segment file is still on stable storage before `meta.json` names it. On Linux a plain `fsync` already flushes the drive, so nothing changes there.
5. **Text and attributes.** A word right after a JSON escape (`\nRefund` in JSON text) is also indexed without the escape letter, at the same position: before, it was only `nrefund` and could not be found (found by the server agent, ANU-17). Attribute keys with dots are paths (`expand_dots`), so OpenTelemetry's flat `gen_ai.request.model` matches the filter path `gen_ai.request.model`. The tokenizer reads ASCII by byte (same words, faster).

**Correct.**
- Model test: the times now include hour lines (`3_600_000`, `-7_200_000`) and the buckets whole hours, so both ways of `aggregate` (rows + spans, and spans only) are compared with the reference; keys with dots and JSON escapes are in the generated data too. 12 cases pass.
- `crash_between_the_two_commits` (smoke test): a child process aborts exactly between the two commits, in all three durability modes. After open: summaries match the spans, a text join finds the right traces (so a summary and its spans agree on the trace number), saved sums count every span, and with the log on nothing written is lost. A broken repair makes it fail (checked).
- `saved_sums_follow_updates`: a replaced span that changes model and tokens, a deleted trace, a sum above 64 bits. It fails if the writer forgets to take away a replaced span (checked).
- `magpie-stress crash` on the final code (`results/stress-crash-m25-*.json`): see the table below.

**Bugs found tonight. All fixed, each with a test that fails without the fix.**

| # | bug | found by |
|---|---|---|
| 1 | After a crash between the two commits, a deleted trace can have spans but no summary; it got a new trace number, so its summary and its spans disagreed and a join lost it. | `crash_between_the_two_commits` |
| 2 | In `Durability::None` a crash between the two commits left a mixed state: the spans of the last commit were gone, its scores and deletes stayed. Fixed by the undo part of the commit record. | `magpie-stress crash --durability none` |
| 3 | After a crash during a commit, the files that commit had written stay on disk until the next commit, and Tantivy names a delete file `<segment>.<opstamp>.del`: when the same opstamp came again, the next commit failed with "file already exists" and the writer stopped. Fixed: a writer deletes segment files that the last commit does not name when it opens (`remove_unfinished`). Not specific to Magpie: any Tantivy writer that reopens after a crash can hit it. | `magpie-stress crash --durability none`, after 13 kills |
| 4 | (test bug) The smoke tests' "crash copy" of an open store failed when Tantivy deleted a temporary file during the copy. | full test run, once |

**Bulk load, one writer thread** (warm medians in the query rows, ms):

| | heavy, zstd: before | after | small, zstd: before | after |
|---|---|---|---|---|
| load | 81.3 s, 58.5 MB/s | **43.3 s, 109.8 MB/s** | 17.7 s, 45,800 spans/s | **14.2 s, 57,000 spans/s** |
| disk / raw | 0.71 | 0.72 | 0.55 | 0.55 |
| segments at the end | 1 | 8 | not recorded | 3 |
| Q1 word | 0.003 | 0.005 | 0.005 | 0.006 |
| Q2 newest 50 | 0.53 | 0.57 | 0.69 | 0.60 |
| Q3 phrase | 0.014 | 0.025 | 0.041 | 0.045 |
| Q4 one trace | 0.44 | **0.063** | 0.015 | 0.010 |
| Q5 user's traces | 0.40 | 0.23 | 1.02 | 0.56 |
| Q6 sum per model | 0.76 | 0.14 | 4.62 | **0.28** |
| Q7 cross-span | 0.72 | 0.50 | 0.98 | 0.62 |
| Q8 word + kind + time | 0.061 | 0.101 | 0.47 | 0.41 |

- **ANU-10's target is met**: M1 wrote 105 MB/s on heavy data and 59,900 spans/s on small data (F15). Now 109.8 MB/s and 57,000 spans/s (95%). In steps, heavy: 81.3 s, then 50.3 s with the second index, then 43.3 s with the new folder type and the faster tokenizer. Small: 17.7, 16.5, 14.2 s.
- Q1, Q3 and Q8 on heavy data are a few microseconds slower: the store now ends with 8 segments, where before every merge rewrote it into one. Q4 is 7x faster for the same reason in reverse (the 20 test traces are no longer all in one big segment's block cache, F16).

**Live writes** (`run.sh <profile> zstd live`: 200 traces open, every span written at start and at end, late scores, a commit every 2,000 writes):

| | heavy: before | after | small: before | after |
|---|---|---|---|---|
| total | 120.1 s | **98.7 s** | 137.9 s | **85.2 s** |
| commit, average of first / last quarter | | 624 / 706 ms | 165 ms | **97 / 101 ms** |
| commit, max | | 1,051 ms | | 170 ms |

Between item 1 and item 4 the small live run took 264.4 s (commits of about 315 ms): the second index costs a second Tantivy commit, and on macOS each Tantivy commit costs mostly drive flushes. Item 4 took it to 85.2 s.

**Kill tests on the final code** (`magpie-stress crash`, 30 kills per run):

| durability | kills | acknowledged writes | lost | kills that landed between the two commits | result |
|---|---|---|---|---|---|
| `Disk` | 60 | 6,209 | **0** | 7 | pass |
| `Os` | 60 | 27,161 | **0** | 9 | pass |
| `None` | 60 | 6,336 | 1,714 | 6 | pass: always exactly a committed state; without a log, writes after the last commit are lost by design |

"Between the two commits" = when the files were opened read-only after the kill, the summaries counted more spans than the span index held (the `traces/` commit was done, the span commit was not). All of them were repaired by `open`. Seeds 31, `results/stress-crash-m25-{disk,os,none}.json`. Earlier the same night, on code before the last fixes, about 370 more kills ran (seeds 7, 11, 12, 13, 21, 22; result files not kept). Two of those runs found bugs 2 and 3 above; every run after the fixes passed.

`magpie-stress concurrent` (60 s: 1 writer with `Disk` committing every 200 ms, reader threads and read-only processes, as in F15; `results/stress-concurrent-m25.json`): pass, 300 commits (p50 39 ms, max 47 ms), counts never went down, 0 errors.

**30-minute runs (ANU-9, open question O3).** `Disk` durability, commit timer 500 ms, samples every 10 s.

| | soak (`results/stress-soak-m25-1800s.json`) | updates (`results/stress-updates-m25-1800s.json`) |
|---|---|---|
| load | 810 spans/s (400 small + 5 large per tick, a 10 MB span every 120 ticks) | 500 agents, every span written at start and end, late scores: 2,664,075 upserts (1,480/s) |
| memory held, last 10 min | 76 to 121 MB (max over the run 277 MB) | 221 to 302 MB (max 344 MB) |
| segments, last 10 min | 5 to 21 (the same range all run) | 5 to 21 |
| commit p99 per 10 s, last third | 53 to 123 ms | not reported by this mode |
| query p99, last third | 11 to 13 ms (the store grows to 1.46 M spans) | 3.2 ms over the run |
| final check | pass | pass (exact check of 1,333,952 stored spans after reopen) |

**Memory and segment count are bounded** over 30 minutes: flat in the last 10 minutes in both runs. M1's 10-minute run had grown from 55 to 394 MB (F15). (The updates result file has a fixed note "other processes ran on the same machine"; the harness always writes it. One helper agent was reading code during these runs, with no builds or tests.)

**Scale** (`bench/scale`, 8 writer threads, every answer checked against the generator's own count):

Before = F16 (`results/scale-bt-25k-ingest.json`, `-queries.json`, `results/scale-100m-1k.json`; code before M2). After = `results/scale-bt-25k-m25.json`, `results/scale-100m-1k-m25.json` (code of this section, before the thread rule below). Warm medians, ms. Disk in GiB.

| | A: 3,925,153 spans x 25 KB, before | after | B: 100 M spans x 1 KB, before | after |
|---|---|---|---|---|
| load | 590 s, 158 MB/s | **541 s, 173 MB/s** | 974 s, 102,650 spans/s | 1,300 s, 76,941 spans/s |
| store on disk | 75.2, 47 segments | 74.4, 36 segments | 84.5, 49 segments | 82.5, 53 segments |
| Q1 rare word | 0.007 | 0.007 | 0.048 | 0.037 |
| Q2 newest 50 with a common word | 0.95 | 0.95 | 8.4 | 7.0 |
| Q3 phrase | 0.11 | 0.09 | 0.43 | 0.41 |
| Q4 one trace | 0.024 | 0.025 | 0.042 | 0.018 |
| Q5 newest 50 traces of a user | 0.95 | 0.84 | 1.6 | 1.4 |
| Q6 tokens per model, 7 days | 3.1 | **0.18** | 80 | **0.16** |
| Q7 cross-span | 1.1 | 1.1 | 3.0 | 3.7 |
| Q8 word + kind + time | 0.75 | 0.98 | 15.8 | 15.2 |
| Q9 newest 50 traces with a word | 29 | **1.7** | 695 | **22** |
| Q10 newest 50 traces | 2.0 | 1.8 | 15.9 | 25.0 |
| 8 threads, mixed queries | 6,296/s | 7,465/s | 461/s | 648/s |

- **ANU-11 and ANU-12 targets are met** on 100 M spans: Q9 22 ms (target under 50), Q6 0.16 ms (target under 5), both exact.
- Q6's window starts at midnight, so it is all whole hours. **Q11** (new in `bench/scale`) is the same sum on a window that starts 20 min after an hour and ends 39 min before one: the saved sums then need the spans of the two edges. On 10 M spans: 1.9 ms (Q6: 0.15 ms). Not yet run on 100 M.
- **Q7 and Q10 got slower on B, and the cause was found**: the summaries now live in a small index with few, large segments (5 for 865,000 traces), and a query used many threads only when an index had 8 segments or more. With "2 segments and 50,000 documents" (commit `c736652`), on a 10 M store, the same store and a new process for both: Q10 8.2 to 3.3 ms, Q9 6.6 to 3.6, Q7 1.8 to 1.3; the others the same. The A and B columns above are from before this change.
- **Load of 100 M small spans is slower than F16.** A 10 M load with the same flags: the code at the end of M2 (`4aacb74`) took 188.8 s (52,964 spans/s), this code 120.9 s (82,681 spans/s). So this section made the load 1.56x faster than the end of M2. F16's code (before M2) was not run at 10 M, so the part of the loss that M2 caused is not measured; at 100 M this code is 25% below F16. A profile of the 10 M load: the writer thread spends about 61% of its time in commits, waiting for Tantivy's 8 indexing threads to finish their segments, and most of the rest waiting for room in their queue. The indexing threads are the limit, and they share 10 cores with the in-process data generator and the merges. ANU-28.

**Limits.**
- One machine (Apple M5, 10 cores, 24 GB, macOS). The drive-flush change is reasoned from Apple's `fsync`/`F_FULLFSYNC` documentation and tested with `kill -9`, not with power loss. A power-loss test needs other hardware: OPEN.
- After a power loss in the middle of a commit, Tantivy's list of managed files may miss that commit's files; `remove_unfinished` deletes them by name at the next open, so they do not block the next commit.
- A read-only process can see `traces/` one commit ahead of the spans for a moment (it reloads each index on its own): a summary or a saved sum can count spans it does not see yet. The writer process always sees both at one commit. ANU-27.
- Saved sums answer only filters on kind, model and time. Sums with a text filter or per user still visit every span (Q8 is one: 0.4 ms on small data, 16 ms on 100 M spans in F16).
- Synthetic text, except in F19.

## F19. Real prompt data

**Status: PROVEN** (`bench/real/`, `results/magpie-zstd-real-swe-smith.json`, `results/magpie-zstd-real-wildchat.json`; rerun: `bench/real/README.md`). Date: 2026-11-29. Closes open question O5 for these two data sets.

Until now all benchmark text was random words (F1). `bench/real/convert.mjs` turns two public data sets into the same span format, with the same planted needles, so all 8 checks are exact. Sources, licenses and the mapping are in `bench/real/README.md`:
- **real-swe-smith**: SWE-agent coding runs with tool calls (SWE-smith-trajectories, MIT). 6,026 traces, 341,370 spans, 1.20 GB. Real model text and tool output, 3 models. 64% of spans hold JSON or code. 2 system prompts in all traces.
- **real-wildchat**: real people chatting with GPT-3.5 and GPT-4 (WildChat-1M, ODC-BY). 119,714 traces, 454,445 spans, 0.90 GB. 39% of spans mostly in a non-Latin script; half the conversations are not in English. No tool calls, so Q7 and Q8 are 0 (they check only that an engine returns 0).

Made-up parts, so not real: users, trace ids, token counts (characters / 4), and all SWE-smith times.

**Magpie on real data** (zstd, one writer thread, same code and machine as F18; warm medians, ms):

| | synthetic small (F18) | real-swe-smith | real-wildchat |
|---|---|---|---|
| raw bytes per span (the ndjson line) | 1,398 | 3,501 | 1,979 |
| load | 14.2 s, 57,000 spans/s, 80 MB/s | 9.8 s, 34,800 spans/s, **122 MB/s** | 12.8 s, 35,500 spans/s, 70 MB/s |
| disk / raw | 0.55 | **0.44** | 0.73 |
| Q1 word | 0.006 | 0.006 | 0.005 |
| Q2 newest 50 | 0.60 | 0.66 | 0.50 |
| Q3 phrase | 0.045 | 0.021 | 0.019 |
| Q4 one trace | 0.010 | 0.055 | 0.005 |
| Q5 user's traces | 0.56 | 0.17 | 0.55 |
| Q6 sum per model | 0.28 | 0.089 | 0.31 |
| Q7 cross-span | 0.62 | 0.49 | 0.016 (0 traces) |
| Q8 word + kind + time | 0.41 | 0.14 | 0.005 (0 spans) |

All 8 answers are correct on both.

- **No large difference from the synthetic data**, so no new ticket. Query times are of the same size. Loading is about as fast per byte; per span it is slower because real spans are bigger.
- **Real coding-agent text compresses better** (0.44 of raw on disk): JSON, code and repeated tool output.
- **Chat text in many languages costs more disk** (0.73): more distinct words, and one word per Chinese or Japanese character.
- A first load of real-wildchat on a busy machine took 388 s (ANU-22). On a quiet machine it takes 12.8 s, and the code from before F18 takes 13.8 s: it was the busy machine.
- One fix was needed in the converter, not in Magpie: 111 WildChat spans hold U+2028, which Node's `readline` treats as a line end. The converter writes it as an escape.

**Limits.** Two data sets, one machine. Each model span holds only the messages that are new since the last reply, not the whole conversation, so spans are smaller than in tracers that log the full history each time.

## F20. S3: design and a prototype on local MinIO (research, not yet real S3)

**Status: PARTIAL** (`docs/S3.md`, `crates/s3`; rerun: `docs/S3.md` section 4). Date: 2026-11-29. Real S3 is OPEN (ANU-24); the core does not use S3 yet (ANU-25).

**Design** (`docs/S3.md` has the reasons and the prior art: Quickwit splits and hotcache, SlateDB, S3 conditional writes):
- Segment files are written once and never change, so they upload as they are. A numbered manifest per commit holds both indexes' `meta.json`, the write-log number and a writer epoch. A new manifest is created with `If-None-Match: *`: only one writer can make the next one, a second writer gets 412 and stops.
- The write log stays on local disk; S3 is at most one upload interval behind. Old files are deleted only when no manifest of the last 30 minutes names them, so a slow reader does not lose them.
- Readers fetch 256 KB blocks by range into a local disk cache. At open they fetch the last block of every file in parallel (the footers): without that, the open reads them one after another.

**Prototype** (`crates/s3`): `push` uploads a closed store (both indexes; the span index's `meta.json` last), `pull` downloads whole files and opens the store read-only, `lazy` is a range-reading Tantivy folder with the block cache, `proxy` adds a delay to every request, `cas` checks the conditional PUT. Every reader compares its answers with the same store on local disk and exits 1 on a difference.

**Numbers on a quiet machine** (`results/s3-proto-minio-m25.json`, 2026-11-29). The store: 1,000,000 spans of 1 KB, 16 span segments and 8 `traces/` segments, 827 MB in 153 files. MinIO RELEASE.2025-10-15T17-29-55Z on 127.0.0.1. Every answer equal to the local store's in every run.

| added delay per request | whole files: download + open + first queries | ranges, parallel tail prefetch: open | first run of 5 queries | slowest query | open + 5 queries |
|---|---|---|---|---|---|
| 0 ms | 317 ms | 39 ms | 51 ms | word count, 22 ms | 90 ms |
| 20 ms | 472 ms | 191 ms | 590 ms | word count, 270 ms | 781 ms |
| 50 ms | 922 ms | 411 ms | 1,280 ms | word count, 583 ms | 1,691 ms |
| 100 ms | 1,625 ms | 781 ms | 2,372 ms | word count, 1,080 ms | **3,154 ms** |
| 100 ms, no prefetch | | 10,796 ms | 2,384 ms | word count, 1,090 ms | 13,180 ms |

- The range path's cold open fetches 13.5 MB in 157 requests; the 5 queries fetch 41 MB in 133 requests. A second run in the same process makes 0 requests (each query 0.04 to 3.3 ms). After the 5 queries the local cache holds 55 MB, 7% of the store.
- Two readers at the same time on the same bucket (20 ms): both got the same answers as the local store.
- MinIO refused a second create with `If-None-Match: *` and an update with an old etag: the writer fence works there.
- **Stop condition (PLAN step 8: a cold query over 5 s):** not met in the prototype. With 100 ms added to every request, open and 5 cold queries took 3.2 s, and the slowest single cold query 1.1 s. Without the parallel prefetch at open, the open alone took 10.8 s, so the prefetch (or a hotcache) is required. The decision for real S3 waits for ANU-24.
- Whole-file download is fast here only because localhost moves about 2.5 GB/s; from S3 it depends on bandwidth.

**Limits.** Localhost MinIO is not S3: no network bandwidth limit, no jitter, and MinIO's files were in the OS file cache. The added delay stands in for S3's latency per request. One store of 1 M spans. A store with many more segments is not measured (cold cost grows with segments). The `lazy` path uses raw Tantivy queries, because the core opens only a path (ANU-25).

## F21. The timed runs again on AC power; the 100 M load: two fixes

**Status: PROVEN** (`results/magpie-zstd-*.json`, `results/magpie-live-zstd-*.json`, `results/scale-*-ac.json`, `results/scale-*-f21*.json`, `results/deep-f21-commit-*.json`, `results/stress-*-f21-*.json`; rerun: `bench/magpie/run.sh <profile> zstd [live]`, `magpie-scale run` with the flags in each result file). Date: 2026-11-29. The first table: same engine code as F18 (main at `1b6b04f`). One run at a time, the power checked before each step (`pmset -g batt`: `AC Power`, Low Power Mode off). All 11 runs gave correct answers.

The machine was not as quiet as in the night runs: the laptop was in use (the T3 Code window took about half a core, `ps`), and the battery was charging (10% to about 60%).

The files `results/magpie-zstd-*.json` and `results/magpie-live-zstd-*.json` now hold these runs. The battery runs of F18 are at commit `1b6b04f` (`git show 1b6b04f:results/magpie-zstd-small.json`). The scale runs have new files (`-ac`); the battery ones stay as they were.

| run | F18, battery | F21, AC | |
|---|---|---|---|
| scale generator alone, one core | 673 MB/s | 984 MB/s | faster on AC |
| bulk load, small (0.81 M spans) | 14.2 s | 16.0 s | |
| bulk load, heavy | 43.3 s | 47.2 s | |
| bulk load, real-swe-smith | 9.8 s | 10.0 s | |
| bulk load, real-wildchat | 12.8 s | 13.3 s | |
| live, small | 19,014 upserts/s | 18,787 upserts/s | |
| live, heavy | 2,562 upserts/s | 2,244 upserts/s | |
| scale B load (100 M spans of 1 KB, 8 threads) | 1,300 s | 1,461 s (68,448 spans/s) | |
| scale A load (3.9 M spans of 25 KB, 8 threads) | 541 s | 649 s (144 MB/s) | |
| scale B Q9 / Q6 / 8-thread mix | 22.1 / 0.16 ms / 648 qps | 23.9 / 0.21 ms / 628 qps | |
| scale A Q9 / Q6 / 8-thread mix | 1.73 / 0.18 ms / 7,465 qps | 1.72 / 0.24 ms / 7,063 qps | |
| 10 M load, same flags as the F18 10 M runs | 82,681 spans/s | 70,926 spans/s | |

Query times of the 8 checks (small, heavy, bulk and live) moved by a few hundredths of a millisecond, in both directions.

**What this says.**
1. **The F18 note was wrong where it said that the battery may be the cause of the slower 100 M load.** On battery the one-core generator was 32% slower, but no load and no query was slower on battery than on AC. Every load was 2 to 20% faster in the night runs. Why the AC runs are slower is not measured. Candidates: the laptop was in use, and the battery was charging (heat). So numbers from two different sessions on this laptop can differ by 10 to 20%, also on AC power. Only runs back to back in one session compare well.
2. **The 100 M load gap is in the code** (ANU-28). When each run had written N spans:

| run | 25 M | 50 M | 75 M | 100 M written | load done (after `close`) | `close` and the last commit |
|---|---|---|---|---|---|---|
| F16 (M1.5 code, AC) | 233 s | 476 s | 719 s | 962 s | 974 s | 12 s |
| F18 (battery) | 263 s | 537 s | 821 s | 1,105 s | 1,300 s | 195 s |
| F21 (AC) | 292 s | 606 s | 940 s | 1,243 s | 1,461 s | 218 s |

   The span index had at most 95 segments during the F16 load. In F18 it grew to 2,226 segments and in F21 to 2,426, and `close` waits about 200 s for the merges that are left (68 segments at the end). The big-span load shows the same: `close` took 12 s in F16, 24 s in F18 and 85 s in F21.
   - A profile of a 10 M load (`sample`, 3 s, at 40 s): the 4 merge threads of the span index were busy all the time, and there were about 23 busy threads on 10 cores (8 indexing threads, 8 doc store compressor threads, 4 merge threads, the writer thread, the generator). The merges get too little CPU and fall behind.
   - The code of F16 is not in git on its own (commit `d466af5` has M1, M1.5 and M2 together), so it cannot be run again next to today's code.

**A fix to the harness.** `magpie-scale` reported disk bytes of the store folder without its sub-folders, so `traces/` was not counted since F18. It now counts them.

**The cause, and the fix** (D22). With `commit_interval: None` the store commits on its own when `max_queued_bytes` (256 MB) of spans are handed to the index and not committed. That count used the same size as the write queue: text plus 4 KB per span, for the document and the summary fact (measured on 1 KB spans, F17). But the document goes to the index when the span is applied; until the commit only the text and the summary fact stay. So a 1 KB span counted as 5 KB, and the store committed about every 50 MB of text (computed from the count, not counted), five times more often than the harness's commit every 256 MB. Each commit makes one segment per indexing thread. The F16 code (before M2) made no commits of its own.

The commit count now is text plus 512 bytes per span (`FACT_BYTES` in `store.rs`). The write queue still counts 4 KB per span.

10 M spans of 1 KB, 8 threads, the same flags as above, old and new code back to back, twice (`results/scale-10m-1k-f21-{old,new}-*.json`):

| run | load (after `close`) | spans/s | all spans written at | most span segments during the load |
|---|---|---|---|---|
| old 1 | 143.2 s | 69,819 | 110.8 s | 313 |
| new 1 | 96.5 s | 103,596 | not sampled | 50 |
| old 2 | 137.8 s | 72,546 | 110.8 s | 269 |
| new 2 | 96.0 s | **104,162** | 90.7 s | 58 |

All answers were correct in all four runs. The old code's peak RSS (`ps` style, counts mapped files) was 7.4 GB, the new code's 3.2 to 3.9 GB.

**A second problem, found by the first fix.** With the commit fix alone, three queries that read the `traces/` index got slower: on 100 M spans Q7 3.7 to 7.9 ms, Q9 24 to 42 ms, Q10 26 to 56 ms (`results/scale-100m-1k-f21.json`). A 10 M store of each code, kept and read (`meta.json`): the old `traces/` had segments of 282,559, 281,718, 272,569, 32,853 and 1,541 summaries; the new one had **751,877 of 871,258 summaries in one segment**. A query works on one segment per thread, so the list of all traces ran on about one thread.

The cause is Tantivy's merge rule (`LogMergePolicy`): it merges all segments of one size level at once (8 or more), and the result has no size limit. Which sizes come out depends on chance. The old span index had the same problem the other way: two segments of 3.4 M spans and seven of 0.43 M.

**The fix** (D23, `crates/core/src/merge.rs`): our own merge rule. It keeps Tantivy's size levels, but splits each merge into parts whose result stays under a cap; a segment over half the cap is not merged again, unless a third of it is deleted.
- Spans: the cap is twice `final_segment_bytes` (as a document count from the average span size). Before, a segment could reach 8 times that size.
- `traces/`: the cap is 1/8 of all summaries (at least 50,000), so the trace list and the joins can run on 8 threads.
- Tests: `merge.rs` (no merge goes over the cap, Tantivy's rule does; a big segment stays out; a segment with many deletes is merged alone). Model and smoke tests pass.

10 M spans, old code and both fixes back to back, twice (`results/scale-10m-1k-f21b-*.json`):

| run | load | spans/s | Q7 | Q8 | Q9 | Q10 | Q11 | 8-thread mix |
|---|---|---|---|---|---|---|---|---|
| old 1 | 140.3 s | 71,278 | 1.27 | 1.77 | 3.59 | 3.28 | 1.95 | 4,674 qps |
| both fixes 1 | 90.8 s | 110,164 | 1.21 | 2.34 | 2.63 | 2.43 | 3.56 | 3,963 qps |
| old 2 | 133.8 s | 74,727 | 1.28 | 1.75 | 3.52 | 3.22 | 1.97 | 4,650 qps |
| both fixes 2 | 87.4 s | **114,378** | 1.21 | 2.31 | 2.65 | 2.33 | 3.48 | 4,329 qps |

(query times: warm median, ms.) All answers correct. Q9 and Q10 are now faster than the old code. **Q8 and Q11 are slower at 10 M** (both have a time filter on spans), and so is the 8-thread mix (7 to 15%). They were already slower with the commit fix alone (Q8 2.3, Q11 3.4), so the new span segment layout causes it, not the merge rule. On 100 M spans the same two queries moved 5% (Q8 15.3 to 16.0 ms, Q11 14.9 to 15.7 ms). A likely cause: spans come in time order, and a time filter can skip a segment only when its time window is outside the filter; how the windows end up spread over segments changed. Not measured: ANU-35.

**Both fixes at full size** (`results/scale-100m-1k-f21b.json`, `results/scale-bt-25k-f21b.json`), against the AC runs of the old code at the top of this section and the commit fix alone (`-f21`). Same session, same flags. Query times: warm median, ms.

| 100 M spans of 1 KB | old (AC) | commit fix | **both fixes** |
|---|---|---|---|
| load | 1,461 s, 68,448 spans/s | 1,081 s, 92,514 spans/s | **956 s, 104,564 spans/s** |
| most span segments during the load | 2,426 | 189 | 204 |
| span segments at the end | 52 | 68 | 82 |
| Q2 newest 50 spans with a word | 7.21 | 7.68 | 6.74 |
| Q3 phrase count | 0.40 | 0.50 | 0.54 |
| Q5 newest 50 traces of a user | 1.46 | 1.81 | 1.38 |
| Q6 tokens per model, 7 days | 0.21 | 0.21 | 0.17 |
| Q7 cross-span query | 3.71 | 7.87 | **2.71** |
| Q8 word + kind + 7 days | 15.27 | 15.98 | 15.47 |
| Q9 traces with a word | 23.90 | 42.09 | **18.17** |
| Q10 newest 50 of all traces | 26.21 | 55.92 | **16.88** |
| Q11 tokens per model, 6 days and some hours | 14.88 | 15.66 | **8.96** |
| 8-thread mix | 628 qps | 537 qps | 620 qps |

| 3.9 M spans of 25 KB (98 GB) | old (AC) | commit fix | **both fixes** |
|---|---|---|---|
| load | 649 s, 144 MB/s | 601 s, 156 MB/s | **555 s, 169 MB/s** |
| span segments at the end | 30 | 29 | 66 |
| Q2 / Q3 | 0.94 / 0.09 | 0.92 / 0.08 | 1.04 / 0.14 |
| Q7 / Q8 | 1.14 / 1.02 | 1.30 / 0.93 | 1.14 / 0.80 |
| Q9 / Q10 / Q11 | 1.72 / 1.78 / 1.24 | 2.23 / 2.41 / 1.27 | 1.95 / 1.96 / 0.94 |
| 8-thread mix | 7,063 qps | 6,271 qps | **6,246 qps** |

All answers correct in every run (0 failures in the mixes). The 100 M load is now faster than F16's 974 s, the best before (ANU-28).

**What got worse.** With big spans the 8-thread mix is 12% slower (7,063 to 6,246 qps), and Q2, Q3, Q9 and Q10 are 0.05 to 0.23 ms slower. The mix was already as slow with the commit fix alone (6,271 qps, 29 segments), so the new segment count (66, because a segment is now at most twice `final_segment_bytes`, before up to 8 times) is not the cause. Not explained yet (ANU-36). On small data the bulk loads did not change (`results/deep-f21-commit-*`: small 15.91 and 15.89 s, heavy 51.3 and 48.2 s, one run each, with the commit fix alone): that harness commits every 64 MB, and the commit counts were the same (17 and 64).

**Checks on the final code.** Unit, smoke and model tests (`cargo test -p magpie-core`), `magpie-server` tests, the Node package (14 tests and the 8 checks), `bench/magpie` dev and dev live (all correct). `magpie-stress memory` (with the commit fix, before the merge rule) with 50 MB and 50 KB spans passed with peaks of 321 to 1,403 MB, the same or lower than F17's file (`results/stress-memory-f21-disk.json`, `results/stress-memory-os.json`). `magpie-stress crash` on the final code: `Disk` mode 30 kills, 3,253 acknowledged writes, 0 lost; `Os` mode 30 kills, 14,250 acknowledged writes, 0 lost (`results/stress-crash-f21-{disk,os}.json`).

**Limits.** One laptop, synthetic text, one run of each full-size test. The 10 M comparisons ran twice each, back to back. The other engines in `results/TABLES.md` were measured on earlier days; this section shows that runs on two days can differ by 10 to 20% on this laptop.

## F22. How other trace products store and query traces

**Status: PROVEN for open-source schemas (read in the source at the commits below). SECOND-HAND for closed products (their public docs).** Date: 2026-11-29. Ticket ANU-31 (the full tables per product, with a link for each fact). No runs: this section has no times of ours.

Sources. Code: langfuse/langfuse `969a060`, Helicone/helicone `9254d10`, comet-ml/opik `ae3af5e`, Arize-ai/phoenix `2676de0`, lmnr-ai/lmnr `95cc998`, mlflow/mlflow `f7c099c`, mastra-ai/mastra `9900fbd`, wandb/weave `a1dfc3a` (the last commit with the trace server in it; it moved to a repo we cannot read on 2026-10-13, PR #8018). Docs: LangSmith (trace-query-syntax, filter-traces, self-host-smithdb-architecture, usage-and-billing), Datadog (DataDog/documentation `aff325a`, `llm_observability/`), Braintrust (brainstore-architecture blog, SQL reference, retention). Public sources only. Four claims were checked again by hand in the code: Langfuse's text index on `lower(input)`/`lower(output)` (`0039_create_events_full.up.sql`), Opik's `ilike` filter (`FilterQueryBuilder.java`), no text index in Phoenix's migrations, Laminar's span sort key.

**Where the data lives.**

| product | engine | spans of a trace together on disk | text index on input/output | retention |
|---|---|---|---|---|
| Langfuse v4 | ClickHouse, events to S3 first | no: (project, minute, hash(trace)) | ClickHouse text index, tokens; the UI adds ILIKE | per project, at least 3 days |
| LangSmith | ClickHouse, or SmithDB (object storage + Postgres) | not stated | token set, at most 2,000 tokens per field | 14 / 180 / 400 days |
| Datadog | not public | not public | free text, first 20,500 characters only | 15 days (to 90) |
| Braintrust | Brainstore: WAL on object storage, Tantivy segments | yes | inverted index, opt-in per project | 14 to 180 days |
| Laminar | ClickHouse + Quickwit | yes | Quickwit with positions, ids only | 90 days (Quickwit) |
| Opik | ClickHouse | yes | none, ILIKE scan | 14 / 60 / 400 days / no limit |
| Weave | ClickHouse | no: (project, time, id) | token bloom filter (skips blocks only) | per project |
| Helicone | ClickHouse, bodies on S3 | no tree: one row per request | n-gram bloom filter, ILIKE | bodies 3 months |
| Phoenix | Postgres or SQLite | no | none, substring | days or count |
| MLflow | SQL (SQLite, Postgres, MySQL) | no | none, LIKE / RLIKE on the span JSON | archival per experiment |
| Mastra (ClickHouse store) | ClickHouse | yes | the store refuses it | config |

**What this says.**
1. F13 named 5 open tools, all on ClickHouse. With Phoenix, MLflow and Mastra read too, 6 of the 8 open tools use ClickHouse; Phoenix and MLflow use SQL databases with no text index.
2. Only 4 products have a real inverted index on prompts: Langfuse v4 (since 2026), LangSmith, Braintrust, Laminar. Two of them use Tantivy (Braintrust, and Laminar through Quickwit). The others scan, or use a bloom filter and then scan.
3. Every index has a limit that Magpie does not have today: LangSmith keeps 2,000 tokens per field, Datadog reads 20,500 characters, Laminar keeps 90 days, Braintrust needs a switch per project. Magpie indexes all text with positions (F15, F16). This is a reading of their docs, not a test.
4. Two closed engines keep data on object storage in segments that never change (Brainstore, SmithDB). That is the Magpie design (F10, F20).
5. Many products keep one summary row per trace (Laminar `traces_replacing`, Braintrust `summary`, Mastra `trace_roots`, MLflow `trace_info`) and daily rollups (MLflow). Magpie does the same (summaries F16, saved sums F18).
6. Cross-span queries exist in LangSmith (`tree_filter`), Braintrust (`ANY_SPAN`) and Mastra (`spans.some`). Q7 and Q9 test this shape.
7. Most open tools search text as a substring (ILIKE), not as words. Magpie has words and phrases only.

**Query shapes that our benchmark does not test** (number of the 11 products that have it): session list (10), attribute = value (11), tags (9), traces by score (7), substring (6), light list rows (6), time series (5), deletes (5), cursor paging (4), score sums (4), percentiles (2 seen in code or docs), top-N users by a sum (1).

**What our data model lacks** (number of products that have it): tenant id (10), session as its own row (4), a usage map with cache tokens (5), input and output cost and a price table (6), time to first token (5), short previews for list rows (5), text search in metadata and errors (3).

**New checks** (OPEN, not built; ANU-47): Q12 substring, Q13 sessions, Q14 duration percentiles, Q15 attribute + tag + text, Q16 traces by score and score sums, Q17 cursor pages, Q18 top 10 users by cost, Q19 hourly time series.

**Their numbers (SECOND-HAND, not checked):** Langfuse: 90% of updates come within 10 s; data grew 19x in 2025; v4 table loads "from seconds to tens of milliseconds". Braintrust: 100,000 spans/s; a typical span 50 KB, a trace 10 MB; p90 traces tens of GB.

**Limits.** Public code and docs only, read on one day, each repo at one commit; they change. Closed products: docs only; Datadog's storage is not public. We did not run any of these products. We did not read every query path; "none" means a search of the migrations found nothing. The product counts are from our reading of 11 products, not a survey.

## F23. Benchmark checks Q12 to Q19 (from F22)

**Status: BUILT, no times yet** (`bench/SPEC.md` "Extra data" and "Checks Q12..Q19"; `bench/extra.mjs`, `bench/extra-verify.mjs`; `bench/magpie`; `bench/scale`). Date: 2026-11-29. Ticket ANU-47.

Eight checks that real products run (F22), each with an exact answer.

**The base data did not change.** All files in `results/` (15 engines) were made on it, so a change would make them impossible to compare with new runs (D28). The sha256 of `spans.ndjson` and `truth.json` for dev, small and heavy is the same before and after; `gen.mjs` is not changed. The base data has no session, environment, tags, attributes, cost or scores, so `bench/extra.mjs` writes them to a second file, `data/<profile>/extra.ndjson`, with its own random seed: the spans of every 10th user's traces again (same ids, times, text, tokens) with a session id (user + day), `environment` (prod in 3 of 5 traces), tags and an `env` attribute on the root span, cost from a price table; 3% of those model spans again later with an error; and `quality` scores on 30% of all traces, written 1 minute to 2.8 days late, 20% of them twice. A harness loads it after Q1..Q8 (timed apart) and runs Q12..Q19 in a new process. `bench/extra-verify.mjs` checks `truth-extra.json` by full scans: equal on dev, small and heavy.

At scale (`bench/scale`), the truth for Q13, Q14, Q18 and Q19 comes from the spans the generator already makes, with no new random draws: the 13 old truth fields are the same as with the old binary (300,000 x 1,000 and 20,000 x 5,000), and `--verify` checks the new ones.

| check | what | Magpie today |
|---|---|---|
| Q12 | substring inside longer words (`aggish`, picked from the word list) | not supported (ANU-42); the word search for it finds 0, checked |
| Q13 | newest 50 sessions with totals | not supported (ANU-39) |
| Q14 | p50/p95/p99 of model call duration per model, 7 days | not supported (ANU-41) |
| Q15 | traces: root `env=prod` AND tag `beta` AND a word | yes, one `find_traces` call |
| Q16a | traces with score `quality` < 0.3 | yes, `any_score` |
| Q16b | average `quality` per day | not supported (ANU-45) |
| Q17 | trace list pages 1, 10, 100, 1,000 | yes, but the harness builds the cursor from `filter.to` (ANU-40); marked `*` |
| Q18 | top 10 users by cost, 7 days | yes, but the harness picks the top 10 (ANU-41); marked `*` |
| Q19 | per hour, prod model calls: count, errors, tokens, cost | yes, but from 2 `aggregate` calls joined by the harness; marked `*` |

On dev all answers that Magpie gives are correct (`RESULTS=/tmp/... bench/magpie/run.sh dev zstd`).

**Update, same day (after ANU-41, D29):** Q14, Q18 and Q19 are now one engine call each, in `bench/magpie` and in `bench/scale`: exact percentiles per model; top 10 by `sort` + `limit`; the error count as a metric. Correct on dev and on a 20,000-span scale run with `--verify`. Magpie now answers 6 of the 9 checks, 5 of them without help from the harness (Q17 still builds its cursor in the harness, ANU-40). Not supported: Q12, Q13, Q16b.

**Limits.** The enriched fields are only on every 10th user's traces (on dev: all users), so on heavy some answers are small (Q15: 22 traces, Q19: 76 hours). At scale, model calls never fail, so the Q19 error counts are 0. The Q12 string depends on the word list (macOS here). Live mode does not run Q12..Q19 (its load writes its own scores). The other 14 engines' harnesses do not have Q12..Q19 yet. No times yet.

## F24. A dropped store could break the next open in the same process

**Status: FIXED** (`crates/core/src/store.rs`, the end of the writer thread; tests: `drop_then_open_again_at_once` in `crates/core/tests/smoke.rs`, the model test). Date: 2026-11-29. Ticket ANU-49.

**Found by** the Python helper (ANU-33): `model_small` failed 2 of 8 runs on a busy machine with `FileDoesNotExist(".../traces/<segment>.term")`. A new check in the model test's crash copy (every segment that a live `meta.json` names must be on disk) turned it into "engine bug: a segment named by the live meta.json is not on disk". The log showed every failure right after `REOPEN after drop`, never after `close`.

**Cause.** In Tantivy 0.27, dropping an `IndexWriter` marks its segment updater as killed (no new tasks) and frees the index's writer lock at once, but tasks that are already queued still run: the end of a merge then writes `meta.json` and deletes the merged segments' files. The store's drop committed and then dropped its two index writers without waiting. A store opened again right away on the same folder read the old `meta.json` and could not open files that the old merge had just deleted; its writer could also run next to the old tasks.

**Fix.** When a store is dropped, its writer thread waits for the merges of both indexes (`wait_merging_threads`), as `close` does.

| run | before the fix | after |
|---|---|---|
| model test, seed 24 alone | 1 of 30 and 1 of 32 runs failed | 0 of 120 |
| `model_small` (32 seeds) | 2 of 8 runs failed | 0 of 8 |
| `drop_then_open_again_at_once` (new) | 3 of 6 runs failed (the dropped stores' merges still wrote files after the last `close`) | 0 |

**Who it hit:** only a store that is dropped without `close` and opened again in the same process: a Node or Python store collected by the garbage collector, a server that opens a store again. A crash is not affected: the process and its queued tasks are gone. **The cost:** drop now waits for running merges, like `close`.

**Limits.** One machine (macOS). The failure needs a merge that ends in the moment between the drop and the next open, so it is rare and depends on the load.

## F25. Many tenants in one process: one store per tenant, or one shared store

**Status: MEASURED for counts** (memory as `phys_footprint`, threads, open files, disk, segments) on one Mac with synthetic text; **times are from a busy machine and are NOT results.** Date: 2026-11-29. Ticket ANU-34. Harness `bench/tenants` (README has the commands); raw files `results/tenants-*.json`.

10 of 11 trace products key all data by a tenant or project (F22). Two ways for Magpie: **A**, one store per tenant; **B**, one shared store with a tenant field and a filter on every query.

**Option A, one store per tenant** (`many`: tenant of rank r gets `max(10000/r, 5)` spans of 500 bytes, 2 writes and 2 commits each, then every answer checked; default options, commit timer off):

| | 10 tenants | 100 | 1,000, all open | 1,000, at most 100 open |
|---|---|---|---|---|
| stores open | 10 | 100 | **292: store 293 fails** | 100 |
| threads | 211 | 2,101 | 6,133, then 6,144 | 2,101 |
| open files | 33 | 303 | 879 | 303 |
| memory after open, no data | 82 MB | 722 MB | 2,074 MB | 724 MB |
| memory peak after writes | 251 MB | 1,226 MB | 2,933 MB (broken) | 1,100 MB |
| answers checked | 10/10 | 100/100 | none (a commit failed) | 1,000/1,000 |
| disk, smallest tenant | 334 KB, 34 files (1,000 spans) | 83 KB, 27 files (100 spans) | | 52 KB, 27 files (10 spans) |
| disk, all stores | 8.5 MB | 20.4 MB | | 72.3 MB |

- One open writer store costs 21 threads (8 search threads, 2 indexes x 6 Tantivy writer threads, 1 writer thread: the total is measured, the split is from the code), 3 open files and about 7 MB before any write (11 to 25 MB after small writes).
- **Where it breaks:** macOS allows 6,144 threads per process. Store 293 failed to open (`os error 35`), and then a commit of a store that was already open failed too ("index writer was killed"). So a process at the limit breaks its open tenants, not only the new one.
- Smaller options (15 MB heap, `os` durability, 8 MB queue) do not lower the cost: 7.1 against 7.2 MB per open store, the same 21 threads. From the Tantivy code: its term table is 4 MB for every heap of 15 MB or more. Only a core change can lower it (ANU-51).
- Merges work in each store as in one big store (5 to 6 segments after 20 commits). 2,000 open/close cycles of one store: memory 38 MB, no growth. An empty store: 31 KB, 15 files.

**Option B, one shared store** (`shared`: the tenant in `service`, the same kind of exact field a `tenant_id` would be; 100 tenants, 518,865 spans). Measured: the filtered answers equal the tenant's own store in 8 query forms (5 tenants, 2 data sizes); a query without the filter returns other tenants' spans; two tenants that write the same trace and span ids leave one span (the second write replaces the first tenant's span). Disk: the shared store 130 MB, 100 own stores 143 MB. Times (busy machine, not results; median of 15 runs), shared store with the filter / the tenant's own store, ms:

| query | tenant with 100,000 spans | tenant with 1,000 spans |
|---|---|---|
| two-word text count | 1.36 / 0.77 | **0.29 / 0.014** |
| trace join, tenant filter on the trace only | 5.5 / 1.7 | **4.1 / 0.087** |
| sum by model | **3.98 / 0.031** | 0.13 / 0.039 |
| newest 50 by text | 3.9 / 1.7 | 0.38 / 0.16 |

A small tenant pays for the whole shared store (6 to 47 times slower than its own store), and the tenant filter turns off the saved sums, so a big tenant's sums become a scan (about 130 times slower). Estimated, not measured: deleting a tenant in B only marks documents as deleted; the space comes back when merges rewrite those segments.

**Decision (D30): option A,** with the tenant router in `magpie-server` (`--tenants-dir`, header `x-magpie-tenant`, a store opens on demand and closes when idle, at most `--max-open-tenants` open, default 100). Tests: `crates/server/tests/tenants.rs` (tenant A never sees tenant B's spans, traces, sums or scores, also with the same trace ids; bad ids; the open limit and the idle close lose no data; gRPC metadata). Breaking the router on purpose (one shared folder; upper-case ids) made 3 and 2 of them fail.

**Limits.** One Mac (`kern.num_taskthreads` 6,144), synthetic text, at most 100,000 spans per tenant, writes one after the other (no concurrent traffic). Linux limits (`threads-max`, `ulimit -u`, cgroup `pids.max`, `vm.max_map_count`): OPEN. S3: not tested. The server trusts the header: it must sit behind a proxy or Collector that authenticates the caller (ANU-52).

## F26. Sessions, cursor pages, previews, and API keys in the server

**Status: PROVEN for correctness** (the tests below, run on the final code after the three changes were put together). **Times: NOT MEASURED** (ANU-50: a quiet machine). Date: 2026-11-29. Tickets ANU-39, ANU-40, ANU-52. Decisions D31 to D34.

Four gaps from F22 and F25, built by three helpers in parallel and then joined.

**Sessions (D31).** `find_sessions` (filter by user and start time, newest or oldest first, cursor pages) and `get_session` (the row and all its traces, oldest first). One row per session id in `traces/`: trace count, span count, failed spans, tokens, cost, start, end, user, first and last trace, and a preview of the first input and the last output. The writer rebuilds the row of every session that a touched trace was in before or is in after, and the commit record names those sessions, so a stop between the two commits is repaired. A trace with no session id is in no row.

**Cursor pages (D32).** `search`, `find_traces` and `find_sessions` return `nextCursor`; giving it back returns the next page with no offset. The rule while writes go on: a row whose sort key does not change comes exactly once, in order; a new row that sorts before the position (with newest first: newer than page 1) does not come and does not shift later pages; a row whose key changes during the walk can come twice or not at all. A cursor given to another list or with another sort is an error.

**Previews (D33).** `previewChars` on `search` and `find_traces`; session rows always carry 200 characters. One rule for traces and sessions: the root span's input and output; a root with no input gives the input of the earliest span that has one; a root with no output gives the output of the span that ended last among those that have one.

**API keys and TLS in `magpie-server` (D34).** Keys per tenant with `read` and `write` rights in a key file (only SHA-256 hashes), `magpie-server keygen`, the file read again every 2 s, TLS on both ports. `--tenants-dir` no longer starts without `--auth keys` or `--auth trusted-header`.

**Benchmark checks (the table of F23, now).** Q13 is one `find_sessions` call. Q17 is one `find_traces` call per page from its cursor (the harness no longer builds the cursor). Magpie answers 7 of the 9 checks, all with engine calls only. Not supported: Q12 substring (ANU-42), Q16b score sums (ANU-45). On dev: Q13 41 sessions, all 7 correct (`RESULTS=/tmp/... bench/magpie/run.sh dev zstd`; live mode: Q1..Q8 and the 4 live checks correct).

**Checks on the final code.**

| suite | result |
|---|---|
| `cargo test --release -p magpie-core -- --test-threads=4` | 10 unit, 14 model, 15 smoke, 1 doc test: all pass |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 2 between the two commits, 2,229 acknowledged writes, 0 lost (`results/stress-crash-f26-disk.json`) |
| `magpie-stress crash --durability os --n 20` | 20 kills, 3 between the two commits, 10,212 acknowledged writes, 0 lost (`results/stress-crash-f26-os.json`) |
| `cargo test --release -p magpie-server` | 30 pass: 14 unit, 6 API keys and TLS, 1 shared examples, 5 server, 4 tenants |
| server end-to-end (OpenTelemetry JS SDK, tenants + keys + TLS) | ok on Node 24.11 and on Node 25.8 |
| Node package | 94 pass |
| Python package | 17 pass |
| `bench/node/run.mjs dev`, `bench/python/run.py dev` | all 8 checks correct |
| Mastra adapter | its 3 tests pass; Mastra's main suite 72 of 72, the other two suites as in `bindings/mastra/README.md` (no change) |
| shared JSON examples (`testdata/query-examples.json`) | 79, run by the server, Node and Python |

What the model test now checks after every commit and in every crash copy: each session row equals the row computed from the live traces; `get_session` of each session; session lists page by page; every page of span and trace lists with previews; and a walk with writes and commits between the pages, checked against the rule above. The crash test compares every session row after each kill.

**Planted bugs.** On the final code: reversing the order of the input fallback made 4 model tests fail. On their branches before the join, the helpers report 8 more, each caught: a session row that keeps a moved trace, a rebuild that counts a touched trace twice, a repair that forgets the sessions, the copy count of a cursor, the tie order, rights not checked, the tenant header not compared, gRPC ignoring the key (their reports; not run again here).

**Two things the join showed.**
1. The two helpers had two preview rules (sessions: the root span's output; traces: the span that ended last). They are now one function, `Store::trace_texts`, and the session row no longer stores root span ids (schema 5 has two fields fewer than the helper's version). After the change the crash test failed on every kill: its own reference still had the old rule. That was a wrong test, not lost data; with the reference fixed, both runs pass.
2. The end-to-end test failed on Node 25: it refuses an IP address as a TLS server name, and the gRPC client sets one. The test now connects to `localhost`.

**Not measured, and limits.**
- No times: Q13 and Q17 at scale, page 1 against page 1,000, the cost of previews, the commit cost of session rows (ANU-50). A helper's informal comparison on a busy machine (previews from the doc store against a stored preview column; the prototype was not kept) is the only reason given for D33's "not faster": it is not a result.
- Ceilings in the code (marked `ponytail:`): a commit reads every summary of each session it touches, so a session with very many traces costs more per commit; a trace where no span has an input or an output is read whole to learn that.
- `get_session` returns every trace of the session. A cursor is not tied to its filter: given with another filter it returns the rows after that position. `previewChars` has no upper limit.
- Keys: a removed key works for up to 2 s; a new certificate needs a restart; each request compares its hash with every key in the file (not measured with many keys); no key expiry, no limit on failed tries, no client certificates. Tested with one kind of private key file (RSA, PKCS#8).
- Stores of schema 4 are refused, as with every schema change.
- One machine (macOS), synthetic text.

## F27. Timed runs of the new features, and a slower list query found and fixed

**Status: MEASURED** on one laptop, on AC power, one run at a time with nothing else running. Date: 2026-11-29. Ticket ANU-50 (it also closes the "times" part of ANU-39, ANU-40 and ANU-41). Every answer was checked in every run, and the 8-thread mixes had 0 failures. Raw files: `results/scale-10m-1k-f27-*.json`, `results/scale-10m-1k-f27b-*.json`, `results/scale-100m-1k-f27*.json`, `results/scale-bt-25k-f27*.json`, `results/magpie-zstd-small.json`, `results/magpie-zstd-heavy.json`. Code: "the F21 code" is the binary of F21's last runs; "main" is commit `fa1b979` (sessions, cursor pages, previews, the rename); "the fix" is main plus the change described below, which is the code after this section.

Query times are warm medians in ms. Q1 to Q11 are the checks of F16 to F18; Q13 = the newest 50 sessions with totals, Q14 = duration percentiles per model, Q18 = top 10 users by cost, Q19 = sums per hour (F23).

**1. Main against the F21 code.** Two runs each, one after the other, same flags.

**10 M spans of 1 KB: the F21 code and main (`fa1b979`), run in this order**

| | F21 code, run 1 | main, run 2 | F21 code, run 3 | main, run 4 |
|---|---|---|---|---|
| all answers correct | yes | yes | yes | yes |
| load, spans/s | 108,067 | 106,951 | 110,760 | 111,075 |
| Q2, ms | 1.22 | 1.36 | 1.23 | 1.36 |
| Q5, ms | 1.00 | 0.99 | 1.01 | 0.98 |
| Q7, ms | 1.21 | 1.19 | 1.17 | 1.20 |
| Q9, ms | 2.56 | 2.62 | 2.64 | 2.59 |
| Q10, ms | 2.39 | 2.32 | 2.37 | 2.35 |
| Q13, ms | - | 1.45 | - | 1.54 |
| 8-thread mix, queries/s | 4,300 | 3,927 | 4,396 | 3,925 |

- The load did not get slower: the session rows that the writer now keeps (D31) do not show in the load time.
- Q2 (the newest 50 spans with a word) was 11% slower in both pairs, and the 8-thread mix did 9 to 11% fewer queries. In the mix Q2's median went from 4.0 to 4.8 ms. The other checks were the same.

**2. The cause, and the fix.** The list collector (`TopByTimeSeg::collect` in `crates/core/src/query.rs`) read the id column of every matching document to break ties, and since the cursor change (D32) two id columns for spans. But almost every document loses on its time alone. The fix: when the page is full and a document's time is worse than the worst one kept, or it is before the cursor, stop there and read no id. A planted mistake (`<=` in place of `<`, which drops ties at the edge of a page) made 4 model tests fail.

**10 M spans of 1 KB: main (`fa1b979`) and the fix, run in this order**

| | main, run 1 | fix, run 2 | main, run 3 | fix, run 4 |
|---|---|---|---|---|
| all answers correct | yes | yes | yes | yes |
| load, spans/s | 105,633 | 96,373 | 100,289 | 98,090 |
| Q2, ms | 1.56 | 1.21 | 1.36 | 1.09 |
| Q5, ms | 1.00 | 0.99 | 0.99 | 1.00 |
| Q7, ms | 1.23 | 1.27 | 1.21 | 1.23 |
| Q9, ms | 2.57 | 3.98 | 2.58 | 2.62 |
| Q10, ms | 2.37 | 1.83 | 2.36 | 1.82 |
| Q13, ms | 1.52 | 1.50 | 1.45 | 1.48 |
| 8-thread mix, queries/s | 3,727 | 4,168 | 3,368 | 4,479 |

- Q2 is 20 to 22% faster than main (1.21 and 1.09 ms; the F21 code had 1.22 and 1.23 ms in the first table, another batch). Q10 (the newest 50 of all traces) is 23% faster. The mix does 12 to 33% more queries.
- The fix is in the read path only. The load times of this table differ by up to 9% between runs of the same kind, and Q9 of run 2 is an outlier (3.98 ms; 2.57 to 2.62 in the other three): that is the noise of this machine, see the limits.

**3. Full size.** One run each. The first column is from F21 (another session of the same day, shown for reference only).

**100 M spans of 1 KB**

| | F21 (earlier session) | main `fa1b979` | with the fix (final) |
|---|---|---|---|
| all answers correct | yes | yes | yes |
| load, s | 956.4 | 1,021.2 | 969.3 |
| load, spans/s | 104,563 | 97,923 | 103,166 |
| load, MB/s | 99.7 | 93.4 | 98.4 |
| commits | 371 | 371 | 371 |
| span segments at the end | 82 | 77 | 76 |
| disk, GB | 89.61 | 89.88 | 90.59 |
| Q1, ms | 0.06 | 0.06 | 0.06 |
| Q2, ms | 6.74 | 9.14 | 5.55 |
| Q3, ms | 0.54 | 0.52 | 0.51 |
| Q4, ms | 0.02 | 0.02 | 0.02 |
| Q5, ms | 1.38 | 1.50 | 1.29 |
| Q6, ms | 0.17 | 0.21 | 0.20 |
| Q7, ms | 2.71 | 2.98 | 2.62 |
| Q8, ms | 15.47 | 14.97 | 15.99 |
| Q9, ms | 18.17 | 19.94 | 18.71 |
| Q10, ms | 16.88 | 18.55 | 11.97 |
| Q11, ms | 8.96 | 8.85 | 7.73 |
| Q13, ms | - | 6.34 | 5.28 |
| Q14, ms | - | 91.45 | 93.74 |
| Q18, ms | - | 596.30 | 575.72 |
| Q19, ms | - | 51.80 | 51.11 |
| 8-thread mix, queries/s | 620 | 532 | 708 |

**3.9 M spans of 25 KB (98 GB)**

| | F21 (earlier session) | main `fa1b979` | with the fix (final) |
|---|---|---|---|
| all answers correct | yes | yes | yes |
| load, s | 554.5 | 572.8 | 536.5 |
| load, spans/s | 7,078 | 6,852 | 7,316 |
| load, MB/s | 168.5 | 163.1 | 174.2 |
| commits | 362 | 362 | 362 |
| span segments at the end | 66 | 66 | 64 |
| disk, GB | 80.19 | 80.22 | 80.22 |
| Q1, ms | 0.01 | 0.01 | 0.01 |
| Q2, ms | 1.04 | 1.06 | 0.97 |
| Q3, ms | 0.14 | 0.14 | 0.13 |
| Q4, ms | 0.02 | 0.03 | 0.02 |
| Q5, ms | 0.92 | 1.14 | 1.10 |
| Q6, ms | 0.19 | 0.23 | 0.17 |
| Q7, ms | 1.14 | 1.26 | 1.31 |
| Q8, ms | 0.80 | 0.74 | 0.88 |
| Q9, ms | 1.95 | 2.08 | 2.21 |
| Q10, ms | 1.96 | 1.83 | 1.68 |
| Q11, ms | 0.94 | 0.87 | 0.75 |
| Q13, ms | - | 1.76 | 1.84 |
| Q14, ms | - | 3.43 | 3.68 |
| Q18, ms | - | 24.66 | 24.80 |
| Q19, ms | - | 2.16 | 2.21 |
| 8-thread mix, queries/s | 6,246 | 5,388 | 6,225 |

On 100 M spans the final code has the best Q2, Q10 and query mix of the three columns, and the load is at F21's speed (969 against 956 s). Q13 (502,770 sessions) takes 5 ms. With big spans the mix is at the level of F21 (6,225 against 6,246 queries per second).

**4. Pages and previews on 100 M spans** (`magpie-scale pages` on the store of the run above; `results/scale-100m-1k-f27b-pages.json`). The walk returned 50,000 traces with none twice, and each timed page was equal to the page of the walk.

**Trace list pages on 100 M spans, final code: 8,650,433 traces, 76 segments; pages of 50, median of 15 runs**

| page | 1 | 10 | 100 | 1000 |
|---|---|---|---|---|
| ms | 12.45 | 12.50 | 12.56 | 12.64 |

| list of 50 (median of 20 pages), ms | no previews | 200-character previews, first read | previews again |
|---|---|---|---|
| newest spans with a word | 8.09 | 6.65 | 6.19 |
| newest traces | 12.31 | 18.15 | 12.75 |

Page 1,000 costs the same as page 1 (12.64 against 12.45 ms): the cursor needs no offset (D32). Previews add about 6 ms to a page of 50 traces when their spans are read for the first time, and under 0.5 ms when the doc store blocks are in memory. In this run the span list with previews was faster than the one without. The three are measured in a fixed order, no previews first, so the first one may pay for a cold cache (not checked): do not read it as "previews make it faster".

**5. Small and heavy data, with Q13 to Q19** (`bench/magpie/run.sh small zstd` and `heavy zstd`, final code; Q12 and Q16b are not supported).

**bench/magpie, zstd (warm median of 7)**

| | small | heavy |
|---|---|---|
| load, s | 15.45 | 45.44 |
| load, spans/s | 52,438 | 2,784 |
| extra load (Q12..Q19 data), s | 2.50 | 4.54 |
| Q1, ms | 0.005 | 0.007 |
| Q2, ms | 0.569 | 0.518 |
| Q3, ms | 0.039 | 0.025 |
| Q4, ms | 0.010 | 0.065 |
| Q5, ms | 0.644 | 0.224 |
| Q6, ms | 0.199 | 0.150 |
| Q7, ms | 0.669 | 0.492 |
| Q8, ms | 0.419 | 0.101 |
| Q13, ms | 1.109 | 0.731 |
| Q14, ms | 2.326 | 0.328 |
| Q15, ms | 1.464 | 0.486 |
| Q16a, ms | 6.411 | 1.275 |
| Q17, ms | 3.451 | 1.750 |
| Q18, ms | 2.007 | 0.421 |
| Q19, ms | 0.323 | 0.139 |

**What is slow or not explained.**
- Q18 (top 10 users by cost): 576 ms on 100 M spans with 1 M users. Each segment turns every user's group into a string before the groups are merged (read in the code, not profiled). Ticket ANU-53.
- Q14 (exact p50, p95, p99 per model over 7 days): 94 ms on 100 M spans. Exact percentiles read the duration of every span in the range (D29); `approx` was not timed here.
- Big spans: the mix is still 12% under the oldest code of F21 (6,225 against 7,063 queries per second). Not explained (ANU-36).

**Limits.**
- One laptop, synthetic text, one run of each full-size test.
- Runs of the same binary differ here: Q2 at 10 M spans was 1.36 ms twice in the first batch and 1.56 and 1.36 ms in the second, 35 minutes later; 10 M loads were between 96,373 and 111,075 spans per second. Compare only runs that stand next to each other in one table, and the full-size tables only loosely.
- Memory was not measured: `peak_rss_mb` in the result files is the system's peak resident size, which counts pages of the store's files (AGENTS.md), so it is not the engine's own memory. The memory of exact percentiles (8 bytes per ended span, D29) is not measured.
- Q15, Q16a and Q17 are timed on small and heavy only; at 100 M spans the page walk of point 4 stands in for Q17, and the scale data has no attributes or scores. The other engines have no harness for Q12 to Q19, so there is no comparison.

## F28. Research: how engines drop old data, and how well our segments follow time today

**Status: SECOND-HAND for other engines (their public docs, read 2026-11-29); PROVEN for Tantivy 0.27 (its source) and for our own counts (`results/segments-*.json`).** Tickets ANU-35 (research), ANU-37 (retention, not built). No times in this section: the counts do not depend on the machine.

**Why this research.** Every trace product has retention (F22), and Magpie keeps everything forever. The cost of retention depends on one thing: can old data go as whole files, or must files be rewritten?

**What other engines do.** All of them group files by time and drop whole files. None rewrites data to remove old rows as the normal path.

| engine | how files are grouped by time | how old data goes |
|---|---|---|
| Quickwit 0.9 (built on Tantivy) | its default merge rule merges "splits with a similar size, and with a close time span"; a split is not merged again after 48 h | "drops data on a split basis as opposed to individually dropping documents", when `now() - split.time_range.end >= period`. Deletes by query: "expensive: typically a few queries per hour or day" |
| Cassandra (TWCS) | one file per time window; only the newest window is compacted | a whole file is dropped when all of it expired; out-of-order writes put old and new data in one file and block the drop |
| ClickHouse | partitions by the unit of the TTL (for example the day) | `ttl_only_drop_parts = 1` drops whole parts; else expired rows inside a live part need "resource-intensive mutations" |
| Elasticsearch data streams | one hidden index per time span | lifecycle rules "delete unneeded indices" |
| Grafana Tempo | "Blocks in this time window will be compacted together" (`compaction_window`, default 1 h) | blocks older than `block_retention` |
| Grafana Loki | chunks by time | the index drops the chunk references first; the chunk files are deleted after a delay (default 2 h), so readers of the old index still find them |

Sources: quickwit.io/docs/configuration/index-config and /overview/concepts/deletes; cassandra.apache.org/doc/4.0/operating/compaction/twcs.html; clickhouse.com/docs (TTL, ClickStack TTL); elastic.co data-streams; grafana.com/docs/tempo/latest/configuration (the two defaults come from a summary of that page, not a verbatim read); grafana.com/docs/loki/latest/operations/storage/retention. Lucene's `TieredMergePolicy` "freely merges non-adjacent segments; if this is a problem, use LogMergePolicy" (javadoc 10.0).

**What Tantivy 0.27 gives and does not give** (read in its source).
- A segment whose documents are all deleted is removed at the next commit with no merge (`SegmentManager::remove_empty_segments`, `segment_manager.rs`). So "delete everything before a time" is cheap for every segment that lies wholly before it.
- `IndexWriter::delete_query` takes any query, so a time range.
- Its `LogMergePolicy` sorts segments by size and groups them by size level; it does not look at time or at neighbours. A merge rule sees only a segment's id, size and deleted count. Our `CappedMerges` (D23) builds on it, so it can join segments from far-apart times.
- The min and max of a column are in its header: a segment's time range is cheap to read. `Store::segments` now returns it.

**How well our segments follow time today** (`magpie-scale segments`: `results/segments-*.json`). The first three stores get their spans in time order, as live traffic does. The last one is the benchmark's small data set in its live scenario (every span written twice), in the order of its file, which has traces at random times in a 30-day window (`bench/gen.mjs`): that is what an import in no time order looks like.

| | 10 M spans, in time order | 10 M spans, 1,000 traces in flight | 100 M spans, in time order | 810,000 spans, in random time order |
|---|---|---|---|---|
| span segments | 26 | 19 | 76 | 15 |
| segments that cover one moment: mean (highest) | 1.82 (8) | 1.81 (2) | 3.11 (5) | 14.99 (15) |
| widest segment, share of the whole time range | 21% | 21% | 17% | 100% |
| drop the oldest 10% of the time range: spans in whole segments | 0% | 0% | 57% | 0% |
| drop the oldest 25% of the time range: spans in whole segments | 86% | 87% | 86% | 0% |
| drop the oldest 50% of the time range: spans in whole segments | 86% | 86% | 93% | 0% |
| drop the oldest 75% of the time range: spans in whole segments | 86% | 86% | 97% | 0% |
| ... at 50%: segments that cross the cutoff (spans in them, dead ones left) | 2 (2,163,246; 688,256) | 2 (2,161,555; 685,836) | 3 (5,065,997; 3,620,936) | 15 (809,982; 405,152) |
| filter on the newest 1%: spans in the segments it touches / spans that match | 1.08 (2 segments) | 1.11 (2 segments) | 1.69 (5 segments) | 98.57 (15 segments) |
| filter on the newest 10%: spans in the segments it touches / spans that match | 1.10 (16 segments) | 1.10 (9 segments) | 1.11 (16 segments) | 10.08 (15 segments) |
| filter on the newest 25%: spans in the segments it touches / spans that match | 1.41 (20 segments) | 1.41 (13 segments) | 1.08 (27 segments) | 3.99 (15 segments) |
| traces index: segments; mean that cover one moment | 25; 2.48 | 25; 3.23 | 28; 3.15 | 3; 3.00 |

**What this says.**
1. With spans in time order, most old data already lies in whole segments when the cutoff is at 25% of the range or later: 86% at 10 M spans, 86 to 97% at 100 M. For a cutoff at 10% it is 0% and 57%: the oldest segments are the widest. And a moment is covered by 1.8 to 3.1 segments, not 1, and at 100 M spans a segment with 1.5% of the spans covers 17% of the time range: the size-only rule merged segments from far-apart times.
2. The spans that are not in whole segments sit in 2 to 5 segments that cross the cutoff. At 100 M spans and a 50% cutoff those hold 5.1 M spans, 3.6 M of them dead: our "more than 30% dead" rule (D23) would rewrite them.
3. With spans in random time order, every segment covers the whole range. Nothing can be dropped as a file, and a time filter touches every segment. No merge rule can fix that after the fact: such data must be written in time order (the import tool, ANU-32), or retention on it rewrites data.
4. A time filter on the newest 1% of 100 M spans touches segments with 1.7 times the spans that match.

**Next (ANU-35, then ANU-37).** A merge rule that orders segments by the time of their newest span and merges only neighbours in that order, under the size cap of D23 (what Quickwit and Lucene's `LogMergePolicy` do). Then measure: the rows of the table above, the load time, and Q8 and Q11. Retention then is one range delete: whole segments go at the commit, and only the few crossing segments keep dead spans.

**Limits.** Synthetic data. The time-ordered stores come from a bulk load in generation order; live traffic with spans written twice (at start and at end) and late scores was not measured apart from the "1,000 traces in flight" run. Other engines: their docs only, read on one day; we did not run them.

## F29. Segments in time order, and lists that stop early

**Status: MEASURED** on one laptop, on AC power, one run at a time, nothing else running. Date: 2026-11-29. Tickets ANU-35, ANU-56 (and it answers ANU-36). Decisions D35, D36. Every answer was checked in every run; the 8-thread mixes had 0 failures. "Main" is the code of F27. "New" is the code after this section.

**What changed.**
1. **The merge rule (D35).** Both indexes now merge only segments that are neighbours in time. F28 showed why: one commit of a bulk load makes a big and a small segment next to each other in time, Tantivy's rule merged big with big and small with small, and so two rows of segments covered the same time.
2. **Lists stop early (D36).** A list sorted by time (`search`, `find_traces`, `find_sessions`) visits the segments from the newest one on, and stops when the rows it keeps are newer than everything a segment left can hold.

**How the segments follow time (`magpie-scale segments`)**

| | 10 M, main | 10 M, new | 100 M, main | 100 M, new | 25 KB spans, new |
|---|---|---|---|---|---|
| span segments | 26 | 12 | 76 | 97 | 78 |
| segments that cover one moment, mean | 1.82 | 1.00 | 3.11 | 1.00 | 1.01 |
| widest segment, % of the time range | 20.7 | 10.8 | 17.1 | 2.1 | 2.2 |
| drop the oldest 10%: segments that cross the cutoff | 2 | 1 | 5 | 1 | 1 |
| ... dead spans left in them | 999,942 | 999,942 | 4,274,553 | 287,400 | 20,200 |
| drop the oldest 50%: segments that cross the cutoff | 2 | 1 | 3 | 1 | 1 |
| ... dead spans left in them | 688,256 | 688,256 | 3,620,936 | 375,194 | 72,289 |
| traces index: segments | 25 | 15 | 28 | 22 | 22 |
| traces index: segments that cover one moment, mean | 2.48 | 1.00 | 3.15 | 1.00 | 1.00 |

With the new rule a moment is in one segment. After a cut at any of the four cutoffs of `magpie-scale segments` (10, 25, 50 and 75% of the time range), one segment crosses it, and on 100 M spans it holds 0.2 to 0.5 M dead spans where main left 3.4 to 4.3 M (F28). So retention (ANU-37) can drop old data as whole files.

**The two changes together, back to back with main** (`results/scale-10m-1k-f29e-*.json`). Query times are warm medians in ms.

**10 M spans of 1 KB: main and the new code, run in this order**

| | main, run 1 | new, run 2 | main, run 3 | new, run 4 |
|---|---|---|---|---|
| all answers correct | yes | yes | yes | yes |
| load, spans/s | 109,279 | 106,943 | 111,955 | 108,724 |
| span segments at the end | 19 | 12 | 26 | 12 |
| Q1, ms | 0.01 | 0.01 | 0.01 | 0.01 |
| Q2, ms | 1.08 | 0.60 | 1.11 | 0.60 |
| Q3, ms | 0.08 | 0.06 | 0.09 | 0.06 |
| Q4, ms | 0.02 | 0.02 | 0.02 | 0.02 |
| Q5, ms | 1.01 | 0.94 | 0.96 | 0.91 |
| Q6, ms | 0.19 | 0.22 | 0.21 | 0.24 |
| Q7, ms | 1.18 | 1.14 | 1.20 | 1.13 |
| Q8, ms | 2.27 | 1.46 | 2.25 | 1.45 |
| Q9, ms | 2.60 | 2.58 | 2.59 | 2.52 |
| Q10, ms | 1.79 | 0.88 | 1.83 | 0.88 |
| Q11, ms | 3.64 | 4.50 | 3.55 | 4.56 |
| Q13, ms | 1.47 | 1.28 | 1.52 | 1.23 |
| Q14, ms | 15.63 | 17.55 | 14.22 | 17.47 |
| Q18, ms | 68.72 | 79.31 | 67.66 | 77.79 |
| Q19, ms | 11.19 | 12.05 | 11.10 | 11.94 |
| 8-thread mix, queries/s | 4,599 | 8,179 | 4,644 | 8,099 |

- Lists: Q2 (the newest 50 spans with a word) is 44 to 46% faster and Q10 (the newest 50 of all traces) takes half the time. Q8 (a word, a kind and the last 7 days) is 36% faster: the time filter skips segments. The 8-thread mix does 74 to 78% more queries.
- The load is 2 to 3% slower in both pairs.
- **Slower:** Q11 (+24 to 28%), Q14 (+12 to 23%) and Q18 (+15%). These are sums and percentiles over a time range. A query works on one segment per thread, and a time range now lies in fewer, bigger segments (12 where main had 19 to 26), so fewer threads work on it. Ticket ANU-61.

**The merge rule alone is not enough** (`results/scale-10m-1k-f29-*.json`; lists still read every segment):

**10 M spans of 1 KB: the merge rule alone (lists still read every segment), run in this order**

| | main, run 1 | rule only, run 2 | main, run 3 | rule only, run 4 |
|---|---|---|---|---|
| all answers correct | yes | yes | yes | yes |
| load, spans/s | 110,240 | 105,518 | 109,356 | 107,021 |
| span segments at the end | 19 | 12 | 19 | 12 |
| Q2, ms | 1.12 | 1.17 | 1.11 | 1.12 |
| Q8, ms | 2.33 | 1.50 | 2.31 | 1.45 |
| Q10, ms | 1.99 | 2.00 | 1.85 | 2.02 |
| Q11, ms | 3.55 | 4.74 | 3.50 | 4.72 |
| Q14, ms | 16.48 | 17.88 | 15.39 | 17.66 |
| Q18, ms | 69.73 | 77.67 | 72.07 | 77.88 |
| 8-thread mix, queries/s | 4,581 | 4,902 | 4,570 | 4,844 |

Q8 is faster, but at 100 M spans the lists got slower with the rule alone (next table, middle column: Q2 6.77 against 5.55 ms, the mix 600 against 708). The likely cause, not profiled: inside a segment the documents are now in rising time order, so for a "newest first" list every match is better than the worst row kept and pays the full cost; on main the merged parts are in mixed order and many matches lose on time alone. With the early stop the list never reads those segments.

**Full size.** One run each. The first column is from F27, an earlier batch of the same day (reference only, F27 limits).

**100 M spans of 1 KB**

| | main (F27) | merge rule only | merge rule + early stop |
|---|---|---|---|
| load, s | 969.3 | 979.6 | 915.5 |
| all answers correct | yes | yes | yes |
| load, spans/s | 103,166 | 102,078 | 109,229 |
| span segments at the end | 76 | 97 | 97 |
| Q1, ms | 0.06 | 0.07 | 0.07 |
| Q2, ms | 5.55 | 6.77 | 1.86 |
| Q3, ms | 0.51 | 0.57 | 0.57 |
| Q4, ms | 0.02 | 0.02 | 0.02 |
| Q5, ms | 1.29 | 1.56 | 1.13 |
| Q6, ms | 0.20 | 0.19 | 0.21 |
| Q7, ms | 2.62 | 3.11 | 1.70 |
| Q8, ms | 15.99 | 14.01 | 13.88 |
| Q9, ms | 18.71 | 20.50 | 18.08 |
| Q10, ms | 11.97 | 14.38 | 1.26 |
| Q11, ms | 7.73 | 7.47 | 6.62 |
| Q13, ms | 5.28 | 6.75 | 5.41 |
| Q14, ms | 93.74 | 96.06 | 89.79 |
| Q18, ms | 575.72 | 613.46 | 584.62 |
| Q19, ms | 51.11 | 51.10 | 50.46 |
| 8-thread mix, queries/s | 708 | 600 | 1,879 |

**3.9 M spans of 25 KB (98 GB)**

| | main (F27) | merge rule only | merge rule + early stop |
|---|---|---|---|
| load, s | 536.5 | 522.8 | 516.0 |
| all answers correct | yes | yes | yes |
| load, spans/s | 7,316 | 7,508 | 7,606 |
| span segments at the end | 64 | 65 | 78 |
| Q1, ms | 0.01 | 0.01 | 0.01 |
| Q2, ms | 0.97 | 1.03 | 0.64 |
| Q3, ms | 0.13 | 0.14 | 0.14 |
| Q4, ms | 0.02 | 0.02 | 0.02 |
| Q5, ms | 1.10 | 0.80 | 0.78 |
| Q6, ms | 0.17 | 0.21 | 0.29 |
| Q7, ms | 1.31 | 1.04 | 1.03 |
| Q8, ms | 0.88 | 0.71 | 0.72 |
| Q9, ms | 2.21 | 1.64 | 1.54 |
| Q10, ms | 1.68 | 1.44 | 0.63 |
| Q11, ms | 0.75 | 0.82 | 0.99 |
| Q13, ms | 1.84 | 1.40 | 1.33 |
| Q14, ms | 3.68 | 3.47 | 3.54 |
| Q18, ms | 24.80 | 23.82 | 23.38 |
| Q19, ms | 2.21 | 2.28 | 2.29 |
| 8-thread mix, queries/s | 6,225 | 5,593 | 9,336 |

On 100 M spans, Q2 takes a third of the time and Q10 a tenth; the mix does 2.7 times the queries. With big spans the mix is at 9,336 queries per second: above the 7,063 of the oldest code in F21, so the open question of ANU-36 (a mix 12% slower since F21) is gone, by this change and not by an explanation of the old cause.

**Pages of 50 on 100 M spans, ms (median of 15 runs; previews: median of 20 pages)**

| | main (F27) | merge rule + early stop |
|---|---|---|
| trace list, page 1 | 12.45 | 1.26 |
| trace list, page 10 | 12.50 | 1.25 |
| trace list, page 100 | 12.56 | 1.50 |
| trace list, page 1,000 | 12.64 | 2.10 |
| newest spans with a word, no previews | 8.09 | 1.89 |
| newest spans with a word, previews, first read | 6.65 | 2.30 |
| newest traces, no previews | 12.31 | 1.24 |
| newest traces, previews, first read | 18.15 | 3.93 |

The trace list is ten times faster on page 1. A deep page now costs more than page 1 (2.10 against 1.26 ms). Likely cause, not profiled: the rows of page 1 are in the small newest segments, and the rows of page 1,000 are in an older, bigger one.

**Data in no time order** (`bench/magpie` small and heavy: traces at random times, F28), back to back (`results/deep-f29-*.json`):

**bench/magpie small, bulk load: main and the new code, run in this order**

| | main, run 1 | new, run 2 | main, run 3 | new, run 4 |
|---|---|---|---|---|
| load, s | 13.97 | 14.79 | 14.07 | 14.77 |
| Q2, ms | 0.573 | 0.619 | 0.573 | 0.644 |
| Q4, ms | 0.010 | 0.011 | 0.010 | 0.010 |
| Q5, ms | 0.623 | 0.580 | 0.644 | 0.585 |
| Q6, ms | 0.195 | 0.146 | 0.189 | 0.154 |
| Q7, ms | 0.659 | 0.649 | 0.687 | 0.660 |
| Q8, ms | 0.369 | 0.411 | 0.369 | 0.407 |
| extra load, s | 2.23 | 2.22 | 2.23 | 2.22 |
| Q13, ms | 1.090 | 1.071 | 1.116 | 1.086 |
| Q14, ms | 2.309 | 3.900 | 2.296 | 4.008 |
| Q17, ms | 3.414 | 3.917 | 3.426 | 3.872 |
| Q18, ms | 2.106 | 3.290 | 2.011 | 3.236 |

**bench/magpie heavy, bulk load: main and the new code, run in this order**

| | main, run 1 | new, run 2 | main, run 3 | new, run 4 |
|---|---|---|---|---|
| load, s | 42.70 | 45.71 | 43.52 | 43.48 |
| Q2, ms | 0.542 | 0.563 | 0.579 | 0.633 |
| Q4, ms | 0.062 | 0.064 | 0.063 | 0.066 |
| Q5, ms | 0.222 | 0.208 | 0.224 | 0.210 |
| Q6, ms | 0.152 | 0.112 | 0.152 | 0.113 |
| Q7, ms | 0.490 | 0.488 | 0.494 | 0.468 |
| Q8, ms | 0.102 | 0.129 | 0.105 | 0.129 |
| extra load, s | 4.09 | 12.29 | 4.10 | 10.99 |
| Q13, ms | 0.716 | 0.736 | 0.716 | 0.687 |
| Q14, ms | 0.335 | 0.340 | 0.321 | 0.323 |
| Q17, ms | 1.745 | 1.759 | 1.746 | 1.633 |
| Q18, ms | 0.433 | 0.488 | 0.419 | 0.480 |

**bench/magpie small, live load (every span twice, late scores): main and the new code, run in this order**

| | main, run 1 | new, run 2 | main, run 3 | new, run 4 |
|---|---|---|---|---|
| load, s | 84.81 | 82.36 | 85.90 | 85.73 |
| Q2, ms | 0.597 | 0.661 | 0.624 | 0.661 |
| Q4, ms | 0.011 | 0.099 | 0.011 | 0.011 |
| Q5, ms | 0.583 | 0.695 | 0.652 | 0.666 |
| Q6, ms | 0.198 | 0.234 | 0.208 | 0.232 |
| Q7, ms | 0.619 | 0.748 | 0.668 | 0.717 |
| Q8, ms | 0.486 | 0.474 | 0.509 | 0.501 |

- No list gets faster here: every segment covers the whole time range, so nothing can be skipped. The first round of a list is then all segments on all threads, as before.
- **Slower:** Q14 and Q18 on small (+56 to 75%, 1.2 to 1.7 ms: the same fewer-threads effect, ANU-61), Q17 on small (+13 to 15%), Q8 on heavy (about +25%, 0.03 ms), the small bulk load (+5 to 6%).
- **The extra load of heavy takes 11 to 12 s where it took 4 s.** The bulk load leaves 8 segments in both versions. After the extra load main still has 8 and the new code has 6 (and 132 MB less on disk): the new rule merges some of the big open segments when the small commits of the extra load come, and `close` waits for that merge. Main never makes it. It is the step that makes full segments in a long load, done here at a bad moment for this harness.
- Q4 (one trace) on small live was 0.099 ms in one new run and 0.011 ms in the other (main: 0.011 twice): it depends on where the spans of that trace lie after the merges. Not explained further.

**Three versions of the merge rule were needed** (the timed runs of each are kept: `results/scale-*-f29-*.json`, `-f29c-*`, `-f29d-*`).
1. Neighbours in time, 8 per merge: the layout above. A live load of small was 14% slower (97.0 and 96.4 s against 84.5 and 85.0 s, `results/deep-f29v1-*.json`), because small segments with a third dead were written again one by one. Now they wait for the merge with their neighbours, and the live load is as fast as main (table above).
2. "Wait until neighbours fill a segment": fewer, fuller old segments (63 at 100 M), but up to 15 small ones wait at the newest end, where most queries look. Slower at 10 M spans (Q8 3.1 against 2.3 ms on main), no faster at 100 M. Dropped.
3. A flaw found by the segment report in version 2, and present in all: Tantivy does not give a merge rule the segments that a running merge holds, so the segments on both sides of a running merge looked like neighbours, and one merged segment covered 43% of the time range (`results/segments-10m-1k-f29b-trial.json`). The rule now reads all committed segments and treats the missing ones as walls.

**Checks on the final code.** `cargo test --release -p magpiedb`: 14 unit, 14 model, 16 smoke, 1 doc test. Server 30, Node 94, Python 17, the Mastra adapter's 3, the server end-to-end test, `bench/magpie run.sh dev zstd` and `dev zstd live`, the 8 checks through Node and Python: all pass. `magpie-stress crash`: disk 20 kills, 2,078 acknowledged writes, 0 lost; os 20 kills, 8,927 acknowledged writes, 0 lost (`results/stress-crash-f29-*.json`). Planted mistakes: stopping a list on an equal time (`<=`) made 3 model tests fail; skipping a segment that ends at the cursor's time made 5 fail.

**Limits.**
- One laptop, synthetic text. The time-ordered stores are bulk loads in generation order; a long run of live traffic with late spans was not measured.
- The early stop needs segments in time order. An import in no time order gets none of it (ANU-32 must write in time order).
- The count of `find_traces` still visits every segment, so Q13 (sessions in a time range, with their count) did not get faster at 100 M spans (5.41 against 5.28 ms).
- The 100 M and 25 KB columns of main are from another batch (F27): compare them loosely. The 10 M and `bench/magpie` tables are back to back.

## F30. Search in scripts without spaces, combining marks, three case rules

**Status: PROVEN for answers and for size** (`crates/core/tests/languages.rs`, `results/languages-*.json`). Date: 2026-11-30. Ticket ANU-58. Decision D37. One machine. Query times on such text: not measured.

**What was wrong.** A word ended at every character that Rust's `char::is_alphanumeric` refuses. It refuses 1,163 of the 2,543 combining marks of Unicode 17: the Thai and Lao tone marks, the virama and nukta of the Indic scripts, accents written as a character of their own.
- Thai has no spaces between words. The Thai test sentence became 12 pieces cut at its tone marks, and 4 of 5 Thai words were not found.
- Hindi `मनुष्यों` was two words, and a search for the half `मनुष` found it.
- Korean joins a noun and its particle: `인간` did not find `인간은`.
- Case: `ΤΟΥΣ` did not find `τους`, `istanbul` did not find `İstanbul`, `geniessen` did not find `genießen`.

The new test file run on the old code (commit 36839bf): 46 wrong answers in 10 of 16 languages.

**What was built (D37).**
- Thai, Lao, Khmer, Burmese (the scripts that Unicode says need a word list, line-break class SA) and Korean syllables are indexed as pairs of characters that overlap: `ภาษา` is `ภา`, `าษ`, `ษา`. A query is split in the same way. So any run of two or more characters is found, and a phrase query finds it exactly. A zero width space (some writers put it between words) does not end a run.
- A combining mark stays in its word. The table holds the 874 marks that are left after the variation selectors and the marks for symbols are taken out, in 151 ranges; the test `marks_table` makes it again from the Unicode file `UnicodeData.txt`.
- Three case rules: `ß` = `ss`, the Greek final `ς` = `σ`, the Turkish `İ` = `i`.
- Chinese and Japanese stay one word per character.
- The file format changed: `SCHEMA_VERSION` 6. A store of an older build is refused at open.

**What others do** (public docs and source, links in the ticket). Lucene's standard tokenizer makes a run of Thai one token, so a word inside a sentence is not found; its Thai and ICU tokenizers use word lists (0.5 to 4 MB per language). Tantivy's default has the same fault we had. ClickHouse's default text index splits at ASCII separators only. Langfuse has an open issue for wrong Thai search (#17824); its proposed fix scans the text.

**What a user can and cannot search** (with the words rule of F32).

| Script | Can | Cannot |
|---|---|---|
| Thai, Lao, Khmer, Burmese | any run of 2 or more characters | one character inside a run |
| Korean | a noun without its particle (`인간` in `인간은`) | a one-syllable word joined to a particle (`때` in `때부터`) |
| Chinese, Japanese | any character; any run of characters | `權利` does not find `权利` (two forms of one character) |
| Hindi and other Indic scripts | whole words (a half word no longer matches) | other forms of a word |
| Arabic, Hebrew | words as written | a word without its joined particle; with or without vowel marks |
| Greek, Russian | any case | Greek capitals without accents; other forms of a word |
| Turkish | `insan` finds `İnsan` | `AKIL` does not find `akıl` |
| German | `geniessen`, `GENIESSEN`, `genießen` find each other | `wuerde` does not find `würde` |

**Size.** One run each. Text of Wikipedia articles (encyclopedia text, not chat), one article per span. Commands: the header of `bench/real/wiki_text.py`.

| | Thai, old | Thai, new | Korean, old | Korean, new |
|---|---|---|---|---|
| Articles | 20,000 | 20,000 | 20,000 | 20,000 |
| Text | 93.7 MB | 93.7 MB | 24.1 MB | 24.1 MB |
| Tokens | 4,652,548 | 28,491,478 (6.1x) | 2,527,833 | 4,988,953 (2.0x) |
| Different words | 956,371 | 82,716 | 436,225 | 146,200 |
| Word list files (`.term`) | 36.2 MB | 1.2 MB | 6.0 MB | 2.0 MB |
| Position files (`.pos`) | 7.8 MB | 44.0 MB | 4.0 MB | 7.6 MB |
| Whole store | 76,028,939 B | 81,025,287 B (+6.6%) | 26,221,314 B | 27,540,851 B (+5.0%) |

Files: `results/languages-thwiki-old.json`, `-new.json`, `results/languages-kowiki-old.json`, `-new.json`.

**Tests.** `crates/core/tests/languages.rs`: one real sentence per language for 16 languages (from the Universal Declaration of Human Rights; the source link is in the file), a mixed prompt, and a test for marks. For each language: words that must be found, phrases that must be found, strings that must not be found, and a list that pins what the store cannot do (`limits`). The model test has its own copy of the rules. Four planted bugs (Thai as one token; a mark ends a word; no final sigma rule; a zero width space ends a run) each failed 3 to 5 tests. The two real-text data sets (`real-swe-smith`, and `real-wildchat` with chat text in many languages) still pass their 8 benchmark checks with the new rules and with the words rule of F32 (`bench/magpie/run.sh real-wildchat zstd`, run on 2026-11-30, not timed).

**Limits.**
- With pairs alone, a run as "words" matched when all its pairs were in the text, also when they were not together (`สิทธรรม` hit a text with `สิทธิ` and `ธรรม`; in a long Thai text most common pairs are there). F32 ends that: characters with no space between them are found together.
- No word forms (stems), no text without its accents, text in two Unicode normal forms (NFC and NFD) does not find each other, Arabic and Hebrew marks and joined particles stay as written, the Turkish capital `I` is `i`.
- Load and query times on Thai or Korean text were not measured. Thai has 6.1 times the tokens, so expect slower loads of Thai text and bigger phrase reads.

## F31. Filters with AND, OR and NOT, the root span, and ranges of trace totals

**Status: BUILT, answers checked.** No times were measured. Date: 2026-11-30. Ticket ANU-44. Decision D38. One machine.

**What a user can ask now.**
- Spans: a tool call named a or b that did not fail: `{"kind": "tool_call", "or": [{"name": "a"}, {"name": "b"}], "not": {"hasError": true}}`.
- Traces that failed or cost a dollar: `{"filter": {"or": [{"hasError": true}, {"costNanos": {"min": 1000000000}}]}}`.
- Traces with no tool call: `{"filter": {"not": {"anySpan": [{"kind": "tool_call"}]}}}`.
- Traces whose root span is "chat" on the pro plan, and that took 5 s or more: `{"root": {"name": "chat", "attributes": {"user.plan": "pro"}}, "filter": {"durationMs": {"min": 5000}}}`.

**The shape.** A filter is still an object of conditions, and all of them must hold. Three new keys hold more filters of the same shape: `and` (every one holds), `or` (at least one holds; an empty list matches nothing), `not` (it does not hold). Span filters and trace filters both have them. A trace filter also has a range `{min, max}` for each total of the trace (`spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`), `root` (the root span meets a span filter), `anySpan` and `anyScore`. Every older query is valid and has the same answer. The file format did not change.

Rules that are easy to get wrong:
- A span with no value for a field does not have that value: `{"not": {"model": "x"}}` also matches the spans with no model.
- A trace with no ended span has no duration. It is in no duration range, not even `{}`.
- `root` is the one span that the summary names (`rootSpanId`), also when a trace has several spans with no parent, or none.

**How others write it** (public docs, read 2026-11-30): Langfuse has a search bar with `level:(ERROR OR WARNING)` and a JSON list of `{column, operator, value}` in the API. LangSmith has a text language (`or(eq(status, "error"), ...)`) with a filter for the root run and one for any run. Datadog has text with `AND`, `OR`, `-`. Braintrust has a SQL `WHERE` with `ANY_SPAN(...)`. The links are in the ticket.

**What each shape costs** (from the code; not timed).

| Shape | Cost |
|---|---|
| Trace id, user, session, name, error, tag, service, environment, time range | one index lookup each, as before |
| `anySpan` with only `kind`, `model`, `name`, `tag`, `service` or `environment` (or `kind` with `model`, `name` or `hasError: true`), or an `or` of those | saved facts on the summary, no join |
| `root` with only a `name` | one index lookup |
| A range of a total | one pass over a summary column; a segment whose values are all outside the range is skipped |
| A trace `not` | reads the summaries that it leaves out; alone, it visits every summary |
| `anySpan` with `and`, `not`, text, time, attributes, or `or` next to another field | a join: find the spans, then their traces |
| Any other `root` | a join, and one pass over the trace number of every span with no parent |
| Sums with a tree on `kind` and `model` only, a time range at most at the top | the saved sums |

Lists still stop at the newest segments (D36) with every shape.

**Tests.** The model test's generator makes trees to depth 3, with `not`, empty `or` and ranges of totals, for lists, counts, pages and sums, and compares with a reference that evaluates the tree as written. `testdata/query-examples.json` has 43 new cases (33 answers worked out by hand, 10 errors); the server, the Node package and the Python package run them. Seven planted bugs each fail the smoke test and the model test. Two of the seven passed at first (an `or` next to another field in a span condition; saved sums with a time range below the top of the tree): the generator made those shapes too rarely. It now makes them often.

**Limits.**
- No times: the speed of the new shapes, and of the older queries after this change, is not measured here.
- A `root` join reads the trace number of every span with no parent, also for a narrow filter. A `not` alone reads one column for every trace.
- No size limit on a tree. A query with many `or` branches that each need a join runs one span search for each branch.
- Not built: trees on session filters, ranges on span fields.
- The benchmark has a check for a tree since this section: Q20 in `bench/SPEC.md` (traces that failed or cost `COST_MIN` or more, and that have no span of one model). Its answer is checked on `dev`, `small` and `heavy`; its time is not measured yet (ANU-63).

## F32. A words query: characters with no space between them are found together

**Status: BUILT, answers checked.** No times were measured. Date: 2026-11-30. Ticket ANU-62. Decision D39.

**What was wrong.** A "words" query asked only that every piece of the query is somewhere in the text. That is right for `refund policy`. It is wrong when the pieces come from one thing that the user typed without a space:
- Thai and Korean text is indexed as pairs of characters (F30), Chinese and Japanese one character at a time. `สิทธรรม` hit a text that has `สิทธิ` and `ธรรม` in two places. `利权` hit a text with `权利`.
- English had the same fault: `e-mail` hit every text with an `e` and a `mail` somewhere, `user@example.com` every text with those three words, an id with dashes every text with its parts.

**The rule now (D39).** A space makes two words free of each other. Characters with no space between them are found together, in their order. The query text is split at white space, and each part is searched as a phrase of its own (a part of one word is that word). A phrase query does not change. The file format does not change.

Tantivy's own query parser does the same for a word that its tokenizer splits (`generate_literals_for_str` in `query_parser.rs`), and Lucene has it as an option (`autoGeneratePhraseQueries`).

**Tests.**
- `no_space_means_together` in `crates/core/tests/languages.rs`: for Latin, Chinese, Thai, Korean and JSON text, a text that has the thing and a text that has only its pieces in other places.
- The four known wrong hits of F30 (`สิทธรรม`, `利权`, `間人`, `동하다`) and the Tibetan one are now in the "must not be found" lists.
- The model test's reference has the same rule, and its generator makes words queries with joined parts.
- `testdata/query-examples.json`: 4 new cases, run by the server, the Node package and the Python package.
- With the old rule put back, 5 tests fail: 2 in `languages.rs`, 3 in the model test.

**What changes for a user of older builds.** A words query with a sign and no space (`refund,policy`, `a/b`, `can't`) now needs its words next to each other. With a space it is as before.

**Limits.** A part of several words costs a phrase read (positions), not only a word lookup; the time of such queries was not measured. One character of a Thai or Korean run is still not found (F30).

## F33. Retention: old data goes as whole files

**Status: MEASURED for counts** (`results/retention-10m-*.json`, `results/stress-crash-anu37-*.json`; one laptop; made-up data in time order). **Times: NOT MEASURED** (the machine was busy and on battery; the times inside those files are not results). Date: 2026-11-30. Ticket ANU-37. Decisions D40, D41, D42.

**What a user gets.** "Keep 30 days": the store drops older data by itself.
- `Store::drop_before(cutoff)` removes every span that started before the cutoff. The cutoff is rounded down to a whole hour.
- `Options::retention` (Node `retentionMs`, Python `retention_ms`, server `--retention 30d`) calls it when the store opens and then every 10 minutes.
- A span is gone at most 1 hour and 10 minutes after it got too old, while the store is open. The server opens every tenant's store once per hour for this, so about 2 hours and 10 minutes for a tenant with no requests.
- Dropped spans are out of every answer at once: lists, counts, sums, sessions.

**How.** A drop is a commit of its own (D40). Traces with no span left lose their summaries and their scores. Traces that cross the cutoff keep their newer spans, and their summaries are made again from those. Session rows and the saved sums stay exact (the cutoff is a whole hour because the saved sums are per hour). The file format did not change: a new write-log record and three new optional fields.

**10 M spans of 1 KB over 30 days: 865,471 traces, 12 span segments, 175 files, 8,873,122,374 bytes.** Every run passed its end checks: no span older than the cutoff, the span count, the count from the saved sums, the span counts of all summaries, and the trace ids of the spans against the summaries.

| | The older half in one drop | 29 drops, one per day |
|---|---|---|
| Spans dropped | 4,992,912 | 9,666,094 |
| Traces dropped / cut | 432,132 / 10 | 836,394 / 289 |
| Span segments | 12 to 8 | 12 to 4 |
| Segments that went as whole files | 4 | 8 |
| Documents written again by merges | 0 | 0 |
| Dead span documents left on disk | 681,107 | 1,033,565 |
| Files | 175 to 124 | 175 to 68 |
| Bytes | 8,873,122,374 to 5,057,286,777 | to 1,227,168,930 |
| The same run with the rule "write again when a third is dead" | 398,177 written again | 5,714,599 written again |

Files: `results/retention-10m-half.json`, `-daily.json`, `-half-rewrite-dead.json`, `-daily-rewrite-dead.json`.

**Two merge rules (D41).** A segment that crosses the cutoff has dead documents at its old end. With one drop per day, the rule "write a segment again when a third of it is dead" wrote 5,714,599 documents again to drop 9,666,094. The rule we use writes none: such a segment keeps its dead documents if all of it gets old within 7 days, and then it goes as a whole file. The price here: at most 1,033,565 dead documents on disk.

**A bug found on the way: a wrong merge limit after a reopen (D42).** The merge limit came from the spans written since the store opened. With none written, the span size was taken as 1 byte and the limit was the largest one. The first commit after an open then merged 8 finished segments: 8,312,726 of 10 M spans written again (`results/retention-10m-first-day-before-the-limit-fix.json`; with the fix 0, `retention-10m-first-day.json`). Each commit now keeps the text bytes and the count of the last 1 to 2 million spans. This bug was in every store that was opened again and then got a commit, not only with retention.

**Tests.**
- The model test drops at random points and compares with a reference; the crash test drops too (20 kills each at `disk` and `os`: 0 acknowledged writes lost, `results/stress-crash-anu37-*.json`).
- A stop between the two commits of a drop: `open` finishes the drop (smoke test `crash_between_the_two_commits_of_a_drop`).
- 11 planted bugs (a summary of a cut trace not made again; saved sums stay; the log replay skips the drop; `open` does not finish a half-done drop; the writer's cache keeps dropped spans; scores stay; session rows not made again; the cutoff not on an hour; the crossing segment written again; earlier writes not committed first; the span size counted from the open): each failed a test.

**Limits.**
- Counts only. The time of a drop, and any change of the load speed from the merge-limit fix, are not measured (ANU-63).
- Data in time order. With data imported in no time order, no segment can go whole (F28).
- The bytes of dropped spans stay in the one segment that crosses the cutoff until that segment goes. A store with little traffic has no fixed limit on that time below 7 days. Deletes for privacy (ANU-38) need a forced rewrite.
- One value for all tenants of a server. A store drops only while it is open. The machine clock decides: a wrong clock drops data early.
- A trace that was dropped whole loses its scores. A late span starts it again without them.
- An older build must not open a store that stopped between the two commits of a drop.
- A first drop of very many traces holds their ids in memory (only when the store has scores). Not measured.

## F34. Numbers for charts: a time series per value, groups by tag and attribute, percentiles of cost and tokens

**Status: BUILT, answers checked. Speed NOT MEASURED** (the machine was on battery). Date: 2026-11-30. Ticket ANU-60. Decision D43.

**What a user gets.** One `aggregate` call gives the numbers of a chart: per time bucket and per value.
- Cost per model per hour for 7 days: `{"filter": {"kind": "model_generation", "from": .., "to": ..}, "groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}`. A row is `{"key": <bucket start>, "key2": "gpt-4o", "count": 12, "sums": [340000]}`.
- Groups by a tag (`{"field": "tag"}`: a span with two tags is in two groups) and by an attribute path (`{"attribute": "user.plan"}`: text, numbers and booleans; a span with no value is in the `null` group).
- Percentiles of the cost and of the tokens of a span, next to the duration: `{"p": 95, "of": "costNanos"}`.
- Top 10 users by cost, each with all its days: `sort` and `limit` with `thenBy` rank the series (one value over all buckets), not the single rows.

Every older request is valid and gives the same rows (`key2` is in a row only with `thenBy`). The file format did not change.

**How others shape it** (public docs, read 2026-11-30; the links are in the ticket). Langfuse, Braintrust SQL and Elasticsearch `composite` give flat rows with one column per key. Datadog, LangSmith and Elasticsearch `terms` cut the number of groups, not of rows: a row limit cannot give "the top 10 users, each with all days" in one call.

**What reads what** (from the code; not timed).

| Shape | Reads |
|---|---|
| No percentile; a filter on kind, model and time only; grouped by all, kind, model, whole-hour buckets, or whole-hour buckets with `thenBy` kind or model | the saved sums (one row per hour, kind and model), and the spans of the parts of the range that are not whole hours |
| Any other field, a tag, a bucket that is not whole hours, any other filter field | every matching span, from columns |
| Any percentile (also "p95 per model per hour") | every matching span |
| A group by attribute | the span lists of every value of the path in each segment: a path with very many values is slow |

**Tests.**
- The model test's reference computes the new groups, the series order and the percentiles from the live spans. One run of `model_small` (32 seeds) checked 946 aggregates: 451 with two keys, 202 by tag, 124 by attribute, 100 with a percentile of cost, 130 of tokens. The test now fails when a shape is below 1% of the aggregates.
- `testdata/query-examples.json`: 18 new cases with answers worked out by hand (148 in all); the server, the Node package and the Python package run them.
- 14 planted bugs (a span with two tags counted once; the bucket of a negative time; an edge hour of the saved-sum plan counted twice; the percentile of cost taken from the duration; `limit` before `sort`; `limit` cuts rows, not series; ...): the model test failed for each.
- Benchmark checks Q21a (per hour and model: spans and cost) and Q21b (the same with the p95 of the duration) in `bench/SPEC.md`. On `dev`: 40 rows, equal to a full scan.

**Limits.**
- No times: the new shapes, and the old aggregates after this change (the group key in the collector is now a pair), are not measured (ANU-63).
- Percentiles always read every matching span. Day buckets are UTC days. Buckets with no span are not returned.
- Not built: two fields with no time, more than two keys, time zones, a limit per bucket, sums or percentiles of an attribute value.

## F35. Very large traces: 30,000 and 100,000 spans in one trace, a 30 MB span, a light list of a trace's spans

**Status: PROVEN for answers, counts and memory** (`results/stress-bigtrace.json`, command `cargo run --release -p magpie-stress -- bigtrace`). **Times: NOT MEASURED** (battery; the file holds no times). Date: 2026-11-30. Ticket ANU-57. Decision D44. One machine, made-up text, spans with 2 KB of input.

**Why.** Users of other products report that traces of 3,000 to 33,000 spans crash servers and screens, and that requests over 20 to 25 MB are dropped (`docs/market/4-usage-and-complaints.md`). `get_trace` returns every span with its full text: for a big trace that is hundreds of MB in one answer.

**What a user gets.**
- `trace_spans`: the spans of one trace without their text (span id, parent id, name, kind, model, start, end, error flag, tokens, cost), in start order, page by page with a cursor, with the count.
- `get_span`: one full span by trace id and span id, without reading the whole trace.
- In the library, Node, Python and the server (`GET /v1/traces/{id}/spans`, `GET /v1/traces/{id}/spans/{spanId}`).

**The test.** One trace of 30,000 spans and one of 100,000, written in batches of 100 by `upsert` over 61 and 201 commits (37,500 and 125,000 span versions), with 300 and 1,000 other traces around them. Then every span of `get_trace`, every row of the list, the trace summary, the session row and every export line were checked against what was written. After `delete_trace` no span of the trace was left.

Peak memory of the process (`phys_footprint`), each step in its own process:

| Trace | List, one call | List, pages of 1,000 | `get_trace` | JSON of the list | JSON of `get_trace` |
|---|---|---|---|---|---|
| 30,000 spans | 17.2 MB | 5.5 MB | 96.4 MB | 6.5 MB | 74.0 MB |
| 100,000 spans | 44.8 MB | 6.2 MB | 306.1 MB | 21.7 MB | 246.9 MB |

**One span of 30 MB**: written (peak 160.9 MB), found by its last word and by a phrase at its end, fetched with `get_span` (peak 92.9 MB), in the list of its trace (32.9 MB), exported (123.1 MB).

**Limits.**
- The list saves memory and answer size, not work: the parent id is not a column, so the list reads it from the stored span of each row that has a parent (29,999 and 99,999 stored spans here). A column for the parent id would end that; it changes the file format and is not built.
- The row has an error flag, not the status text.
- The write of the 100,000-span trace grew faster than the span count (not timed; a likely cause is the scan of the trace's spans at each `upsert` in `store.rs`). ANU-64.
- After the delete of the 30,000-span trace the disk stayed at 30.5 of 30.6 MB (the dead documents wait for a merge); after the 100,000 one it fell from 101.4 to 2.6 MB.

## F36. Export: every span of a filter as JSON lines, as a stream

**Status: PROVEN for answers and memory** (`crates/core/tests/export.rs`, the model test, `results/stress-export-small.json`, `results/stress-export-scale-2m.json`). **Times: NOT MEASURED.** Date: 2026-11-30. Ticket ANU-59. Decision D45.

**Why.** 9 of 10 products export traces, and users complain about lock-in ("28 hours to pull 29 M rows by API").

**What a user gets.**
- `export`: every span that matches a filter (and so a time range), oldest first, one span per line, in the JSON shape that `write` takes. So the file loads back into Magpie.
- `export_scores`: the scores, as a second call (a score can come long after its trace).
- A stream, not one big answer: the library gives an iterator of chunks, Node an async iterator, Python an iterator, the server a chunked body (`POST /v1/export`, `POST /v1/export/scores`).

**How.** The export reads the commit of the moment of the call from start to end. It opens a segment when it reaches the segment's earliest span and lets it go after its last span. Memory: 16 bytes per matching span of each open segment, one block, and at most about 4 MB of lines per chunk. One span is exactly one line: U+0085, U+2028 and U+2029 are written as escapes. A cost is written as the number that loads back as the same nano-dollars (the plain quotient by 10^9 does not always do that above 2^51).

| Store | Spans | Span segments (most open at one moment) | Bytes of lines | Peak memory of the export |
|---|---|---|---|---|
| `small` (random time order) | 809,982 | 3 (3) | 1.23 GB | 23.2 MB |
| scale test (time order) | 2,000,000 | 8 (2) | 2.95 GB | 52.3 MB |
| the 100,000-span trace of F35 | 104,000 | 12 (11) | 249 MB | 20.8 MB |

Every line was checked (809,982 and 2,000,000 of them).

**Tests.** A round trip: export, load into an empty store with `write` and `write_scores`, then compare every span and the answers of a list of queries. The model test does this on a third of its commits. Four planted bugs (a dropped field; a span of a deleted trace still exported; a line end inside a line; pretty JSON): each fails the export test and the model test. Two of them passed one of the tests at first: the test deleted the trace early and a merge removed the dead spans before the export; and the model test's text had no such characters. Both are fixed.

**Limits.**
- No times. A store larger than RAM is not measured: memory follows the size of the open segments, so a store with random time order (all segments open) needs 16 bytes per span.
- The server has no time limit, no size limit and no cap on exports at one time; an export holds one server thread while a slow client reads.
- No Parquet, no export to a bucket on a timer, no import call (the lines load with `write`). Spans with the same start time have no fixed order in the export.

## F37. Deletes for privacy: all data of a user, a session, a filter or a list of traces

**Status: BUILT, answers checked, counts measured** (`crates/core/tests/delete.rs`, the model test, `results/stress-crash-anu38-*.json`, `results/delete-10m-user0.json`, `results/delete-10m-user4000.json`). **Times: NOT MEASURED** (battery; the times inside those files are not results). Date: 2026-11-30. Ticket ANU-38. Decisions D46, D47. One machine, made-up data.

**What a user gets.** A company must delete a person's data on request. No product of the 10 has "delete a user" as one call (`docs/MARKET.md`).
- `delete_user(id)`, `delete_session(id)`, and `delete_traces` with a list of trace ids or with any trace filter (a tree, D38). An empty filter is refused, so that `{}` cannot delete a whole store by accident.
- The answer says what was done: traces, spans and scores deleted. When the call returns, no query gives the data: lists, counts, sums, sessions, `get_trace`, text search (tested).
- `purge_deleted()` takes the bytes off the disk: it writes again every file that still holds deleted data, and its report says that none is left.
- In the library, Node, Python and the server (`POST /v1/traces/delete`, `POST /v1/purge`, both need the write right).

**What goes.** Whole traces: every span, the summary and the scores. "Of a user" means every trace that has a span of that user; a trace with spans of two users goes whole (a trace cut in half would have wrong sums and a wrong root). A span that arrives later for a deleted trace starts the trace again.

**How (D46, D47).** A delete is a commit of its own, like a drop (D40); the writes before it commit first. Its write-log record holds what to delete (the user, the session, the ids or the filter), so after a crash the delete happens again at the same place among the writes: a span of that user written after the delete stays. The commit record holds one flag: if the process stops between the two commits, `open` finishes the delete by removing every span whose trace has no summary left. Memory is one bit per trace, not an id per span. The file format did not change.

**Crash test** (30 kills each, deletes of all four kinds, drops and purges in the mix):

| | `disk` | `os` |
|---|---|---|
| Acknowledged writes | 633 | 642 |
| Lost | 0 | 0 |
| Delete calls | 45 | 46 |
| Purges | 7 | 7 |
| Kills with a delete in flight | 9 | 15 |
| Of those, between the two commits | 2 | 3 |

After every kill the store equals the reference: no trace is half deleted, and the sums per hour and the session rows match the spans.

**The bytes.** A test writes a span with a word of 40 letters, deletes it and purges: the word is in the log before the commit, in the files after the delete, and in no file under the store folder after the purge (with LZ4; with zstd a raw search cannot see into the document store). The test cannot prove what the drive does with freed blocks.

**10 M spans of 1 KB, 8,000 users, 865,471 traces, 12 span segments, 8,859,644,441 bytes.** One run each.

| | A user with 5% of the spans | A user with 799 spans |
|---|---|---|
| Traces / spans deleted | 43,425 / 500,033 | 59 / 799 |
| Span segments that held a span of the user | 12 of 12 | 11 of 12 |
| Span documents that the merge rule wrote again by itself after the delete | 8,201,035 (4 merges) | 0 |
| Dead span documents left before the purge | 68,539 | 799 |
| Purge: documents written again (both indexes) | 2,343,103 in 20 segments | 11,068,902 in 27 segments |
| Dead documents after the purge | 0 | 0 |
| Bytes after the purge | 8,427,133,311 | 8,859,801,747 |
| Most memory of the process, delete / purge | 151 MB / 367 MB | 23 MB / 178 MB |

**Two things this table shows.**
1. **A purge costs about the whole store, however little was deleted.** A user's spans are spread over almost every file, so to remove 799 spans the purge wrote 11.07 M documents again. Advice: delete all users of a request first, then purge once.
2. **A fault in the merge rule (found here, ANU-65).** After the 5% delete the merge rule itself wrote 8.2 M of 9.5 M spans again. A finished file is one with more live documents than half the size limit; minus 5% the finished files counted as open again and were joined in pairs.

**Tests.** 15 planted bugs (scores stay; saved sums stay; session rows not made again; on replay the delete runs after the later writes; `open` does not finish a half delete; the cache keeps a deleted trace; a trace with two users cut in half; the purge skips files; ...): each failed a test. One run of the model tests made 147 delete calls (125 traces removed) and 43 purges.

**Limits.**
- No times: the delete, the purge, queries with dead documents, ingest while a purge runs (ANU-63).
- `POST /v1/purge` answers when it is done (minutes on a big store): no job status, no log of deletes.
- Copies outside the store folder (S3, backups) are not purged.
- An older build cannot open a store with a `Delete` record in its log, and cannot finish a half-done delete.
- "Never accept this user again" is not built.

## F38. Search inside a word: `contains` and `prefix`

**Status: BUILT, answers checked, counts measured** (`crates/core/tests/languages.rs`, the model test, `results/contains-counts-small.jsonl`, `results/contains-counts-real-swe-smith.jsonl`). **Times: NOT MEASURED.** Date: 2026-11-30. Ticket ANU-42. Decision D48. One machine.

**What was wrong.** Text search found whole words only: `refund` did not find `refunded` or `nonrefundable`. Most trace tools search as a substring (`ILIKE '%x%'`), and their users expect it. The benchmark's Q12 asks for it.

**What a user gets.** Two more text modes next to `words` and `phrase`, in every place a span filter goes:
- `{"text": {"contains": "und"}}` finds `refund`, `funding`, `REFUNDED`: the piece is anywhere inside a word.
- `{"text": {"contains": "fund pol"}}` finds `refund policy`: with a space or a sign in the text, the first piece is the end of a word, the last piece is the start of a word, the pieces between are whole words, all next to each other.
- `{"text": {"prefix": "refund"}}` finds `refunded` (not `nonrefundable`): whole words, and the last one may go on.
- One Thai or Korean character is found inside a run (the limit of F30 for `words`).

**How (D48).** No new index field and no change of the file format. Every segment has a list of its different words (the term dictionary). The store walks that list with a pattern (Tantivy's `RegexQuery` for one piece, `RegexPhraseQuery` for several) and joins the span lists of the words that match. So the cost follows the number of different words, not the amount of text. ClickHouse's new text index does the same ("a dictionary scan"); Elasticsearch and Postgres keep an extra index of 3-character pieces; Langfuse refuses substring searches on big data because they are "slow full-content scans" (public docs, read 2026-11-30, links in the ticket).

**Counts** (the counting tool: `CONTAINS_STORE=<store> CONTAINS_NEEDLES=a,b cargo test --release -p magpiedb --lib contains::tests::counts -- --ignored --nocapture`). "Walk letters" is the number of letters that one walk of every word list reads.

| | `small` (made-up text) | `real-swe-smith` (real coding-agent text) |
|---|---|---|
| Spans | 809,982 | 341,370 |
| Segments | 5 | 4 |
| Different words, input / output | 60,016 / 69,847 | 206,871 / 192,293 |
| Walk letters for one `contains` | 1,786,718 | 2,399,364 |

| Store | Piece | Words that have it | Span list bytes read |
|---|---|---|---|
| `small` | `aggish` (the Q12 needle) | 30 | 6,143 |
| `small` | `ograph` | 1,956 | 534,004 |
| `small` | `tion` | 13,902 | 5,137,884 |
| `small` | `a` | 392,737 | 142,021,884 |
| real | `zqrare` | 4 | 73 |
| real | `kwargs` | 554 | 67,586 |
| real | `config` | 1,656 | 179,099 |
| real | `tion` | 13,928 | 1,940,164 |
| real | `e` | 234,126 | 35,550,951 |

**What the counts say.**
1. The walk does not follow the amount of text: on `small`, a segment of 37,639 spans and one of 727,000 spans both have about 60,000 different words.
2. The walk is paid once per segment: many small segments cost more than a few big ones.
3. A short piece is paid for in span lists, not in the walk: `a` reads 142 MB of span lists on `small`.
4. On real text the word list is bigger: 206,871 different words in 341,370 spans.

**Q12** of the benchmark is a real check now: on `dev` 17 spans, on `small` 2,658, equal to the truth files.

**Limits.**
- Not a byte-exact `ILIKE`: signs and spaces are not in the index, so `a-b`, `a b` and `a,b` are the same.
- **A text of several pieces may match at most 16,384 different words in one segment** (Tantivy's limit for this kind of query); over that the query is refused with a clear error, never a wrong answer. The count is over all pieces together. On the real text, 16,184 words of one word list end with `e` and 7,988 start with `a`: `e a` is refused there. This limit is close on real data and depends on how segments are merged. One piece alone has no limit.
- A one-letter piece reads most span lists. There is no minimum length.
- Words of 256 bytes or more, and the `error` text, are not searched.
- Times: not measured (ANU-63). Before the limit is raised, a text just under it must be timed.

**Tests.** The model test's reference does `contains` the plain way on its own words; its generator makes 18 kinds of such queries (pieces from the start, the middle and the end of words, across two words, across a sign, Han, Thai and Korean pieces, near misses) and a test counts that each kind is made often and that both answers (found, not found) are common. `languages.rs` has cases for Thai, Korean, Chinese, German, Hindi, Greek, Turkish, Russian and the JSON prompt. 23 new shared examples. 11 planted bugs each failed a test. Two of them passed the model test at first: the near misses were made too rarely; and after a change of the generator, a bug that had been caught was no longer caught (the earlier catch was luck). Each rule has a kind of its own now.

## F39. More facts per model call: cached and reasoning tokens, time to first token, cost from a price table, search in errors

**Status: BUILT, answers checked, bytes measured** (`crates/core/tests/usage.rs`, `crates/server/tests/usage.rs`, the model test, `results/stress-crash-anu43-disk.json`, `results/stress-crash-anu43-os.json`, `results/usage-size-small-plain.json`, `results/usage-size-small-usage.json`, `results/planted-bugs-anu43.jsonl`). **Times: NOT MEASURED** (ANU-63). Date: 2026-11-30. Ticket ANU-43. Decisions D49 to D52. One machine, made-up data and prices.

**What was wrong.** A span had input tokens, output tokens and one cost. 7 of 10 products document cached tokens and 5 have a time to first token (`docs/MARKET.md`). Without them a team cannot see how much of its bill the cache saves, how long a user waits for the first word, or search the text of its errors.

**What a user gets.**
- Seven more fields on a span, in every door: `cacheReadTokens`, `cacheWriteTokens` (parts of `inputTokens`), `reasoningTokens` (a part of `outputTokens`), `timeToFirstTokenMs` (milliseconds after the start of the span), `inputCost`, `outputCost` (parts of `cost`), `costComputed`.
- Total tokens stay `inputTokens + outputTokens`: a cached token is never counted twice. A span with a part above its whole is refused with a message that says why (D49).
- A trace and a session carry the sums of the parts. A trace also has its own time to first token: from the start of the trace to the earliest first token of any of its spans, which is what the user waited for (D50).
- The saved sums per hour, kind and model have 6 more sums, so "cached tokens per model per hour" does not read spans. Six more metrics in an aggregate, each also with percentiles: `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `inputCostNanos`, `outputCostNanos`, `timeToFirstTokenMs`. A span with no time to first token (or no cost part) does not count in a percentile.
- A price table (dollars per million tokens, by exact model name; `Options::prices`, `magpie-server --prices FILE`, the `prices` option in Node and Python): a span with tokens and no cost gets its cost once, at write time, stored with `costComputed: true`. A given cost wins. A model that is not in the table gets no cost. A new table changes new spans only. No price list ships (D51).
- `{"errorText": {"words": "timeout"}}` searches the error message, with `words`, `phrase`, `contains` and `prefix`. `text` still means input and output (D52).
- The server maps the OpenTelemetry names (`gen_ai.usage.cache_read.input_tokens`, `cache_creation` and `cache_write`, `gen_ai.usage.reasoning.output_tokens`, `gen_ai.response.time_to_first_chunk` in seconds) and the names of OpenLLMetry, OpenInference and the Vercel AI SDK (`crates/server/README.md`).

**What the providers say (read 2026-11-30).** The OpenTelemetry registry says input tokens "SHOULD include cached tokens", and the cache and reasoning counts "SHOULD be included in" the input or output count ([registry](https://github.com/open-telemetry/semantic-conventions-genai/blob/main/docs/registry/attributes/gen-ai.md)). Anthropic's API gives input tokens WITHOUT the cached ones ([doc](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)); the official OTel instrumentation adds them before it sends. So the server has one guess: a part above its whole means that the sender left the parts out, and the server adds them (the old count stays in the attributes). A sender that leaves out parts smaller than the count cannot be seen: its totals are too low.

**Disk** (`bench/gen.mjs small`, 809,982 spans, one load each through the Node package: `node bench/node/usage-size.mjs bindings/node data/small/spans.ndjson <dir> plain|usage`).

| Load | Bytes of the store |
|---|---|
| No span has the new fields | 640,669,444 |
| All six fields on the 360,207 model calls | 661,946,701 |

That is 59 bytes for each span that has all six fields (the stored values 44, the columns 11, the traces index 4). The text files (`.idx`, `.pos`, `.term`) are the same to the byte. A span without the fields costs nothing: the same data loaded by the code before this change and by this code gave 614,290,586 and 614,150,475 bytes (one load each with `magpie-bench ingest`; no result file was kept).

**Tests.**
- The model test's reference has the rules (`settle_cost`, `summarize`); `model_small` printed 957 sums of a usage field, 348 from the saved sums, 139 percentiles of time to first token, 81 computed costs, 250 error searches.
- 17 planted bugs, all caught (`results/planted-bugs-anu43.jsonl`): 15 in the core (each caught by the model test too; one only there, and it now has a fixed test), 2 in the server mapping.
- Crash test with the new fields in its reference: 20 kills each with `disk` and `os`, 0 writes lost.
- 23 new shared examples (`testdata/query-examples.json`) run by the server, Node and Python.
- A store made before this change is refused: "format magpie schema 6, this build reads magpie schema 7".
- The model test's generator changed, so three bugs were planted again in the rule of F38 (`contains::query`: prefix mode with an open start, a closed last word, open middle words): `model_small` failed on each.

**Two bugs found on the way.** (1) After the rebase on F38, a `contains` query on `errorText` would have searched the input: the field list was named in two places. Fixed. (2) A computed cost above 9 million dollars for one span was 1 nano-dollar off. The rule is a plain float now; it is exact up to about 2 million dollars per span, and the docs say so.

**Limits.**
- No text search inside attribute values (metadata): Tantivy keeps each value as one whole term. Exact match works. A word search needs a second field; its size is not measured.
- Price table: exact model names, one price per model (no price steps, no batch price), one table for all tenants, read at start only.
- Not built: ranges of the new trace totals in a trace filter; token counts by kind of content (audio, image); the Mastra adapter does not fill the new fields.
- Times: not measured. To time on a quiet machine: load speed and Q6, Q14, Q18, Q19 on `small`, and the live scenario (a commit reads 6 more columns per span).

## F40. Import: old traces from files, written in time order

**Status: BUILT, answers checked, counts and memory measured** (`crates/server/tests/import.rs`, `results/import-small.json`, `results/import-small-run2.json`, `results/import-dev.json`, `results/segments-import-small-*.json`, `results/stress-crash-anu32-disk.json`, `results/stress-crash-anu32-os.json`). **Times: NOT MEASURED** (ANU-63). Date: 2026-11-30. Ticket ANU-32. Decisions D53 to D55. One machine, made-up text.

**What was wrong.** A team could not try Magpie on the traces it already has. And data loaded in random time order makes every file of the store cover the whole time range (F28): then a time filter skips no file and old data cannot go as whole files.

**What a user gets.** One command (and one library call in the server crate, `magpie_server::import::import`):

```sh
magpie-server import --dir ./new-store --format magpie spans.ndjson scores.ndjson
magpie-server import --tenants-dir ./tenants --tenant acme --format otlp --memory-mb 4096 --prices prices.json traces-1.json
gunzip -c runs.jsonl.gz | magpie-server import --dir ./traces --format langsmith -
```

- Three formats: Magpie's own export lines (F36), OTLP/JSON lines (the file format of the OpenTelemetry Collector's file exporter; they go through the same mapping as live ingest), and LangSmith runs. `.gz` files and stdin work.
- The input can be in any order. The import sorts it by the start of each span, in pieces that fit half of `--memory-mb`, each piece in a temporary file; then it merges the pieces and writes with a commit now and then (D53).
- It always writes with `upsert`, so a second run of the same file stores nothing twice. There is no resume: a run after a stop starts from line 1 (D54).
- Progress goes to stderr, one line of JSON to stdout. Exit 0 done, 1 error or nothing imported, 2 wrong flags, 130 stopped.
- The seven fields of F39 are kept, also a cost that the first store computed. `--prices` gives the import the server's price table.

**The proof** (`bench/import/run.sh small 256`: `bench/gen.mjs small`, 809,982 spans, 1,228,119,427 bytes of export lines, shuffled by line; two runs).
- The 8 benchmark checks (Q1 to Q8) are true on the imported store.
- Every span is equal: the sorted exports of the direct load and of the imported store have the same sha256 (`3efb293d...`).
- Files that cover one moment (`magpie-scale segments`; 1.0 = no two files cover the same time):

| Store | Span files | Mean (most) |
|---|---|---|
| A direct load in file order (random time order) | 3 | 3.00 (3) |
| The same data shuffled, then imported | 4 | 1.00 (1) |
| The newer half imported, then the older half | 12 | 1.21 (2) |
| One half of the lines, then the other half (the same time range) | 5 | 1.18 (2) |
| The whole file imported twice | 11 | 1.00 (1) |

- Peak memory (`phys_footprint`) with `--memory-mb 256`, two runs:

| Import | Peak, MB |
|---|---|
| The sort alone (pass 1) | 159 and 160 |
| Into an empty store | 256 and 232 |
| The older half into a store with the newer half | 222 and 246 |
| One half of the lines into a store with the other half | 809 and 842 |
| The same file a second time | 1,851 and 1,488 |
| A plain load with `write`, default buffers (for comparison) | 432 and 436 |

- Temporary disk: every span once as JSON, 1,283,198,203 bytes for this input. It is removed on success, on an error and on Ctrl-C; after a kill the next run removes it.
- Restart: the command was made to abort after 20,000 of 30,000 spans (durability `none` and `os`); the second run gave 30,000 spans, 3,750 traces, every span equal.
- 12 planted bugs, each failed a test (the list is in the ticket).

**A change in the engine (D55).** An `upsert` of a span whose trace is new in this commit (no summary in the index, so no span there) no longer asks the index for a delete. Tantivy keeps every delete in memory while a merge runs: with a delete per span the import above peaked at 613 MB (`results/import-small-before-the-upsert-fix.json`), without at 232 and 256 MB. This holds for every caller of `upsert`, also the server's live ingest. The model test fails when the rule is turned around; crash test 20 kills each with `os` and `disk`, 0 writes lost.

**Limits.**
- **The memory limit is not a hard bound.** It holds for the sort, and it is near the limit for traces that the store does not have (one run was 0.3 MB over). An import that replaces stored spans or adds spans to stored traces does not hold it: 1,488 and 1,851 MB.
- **Older data into a store that already has newer data is not clean** (1.21): the store joins the first imported files with its own oldest file while the import runs. Advice: import into an empty store first, then go live.
- A span that comes late for an old trace keeps the order of the span files; its summary moves to the newest file of the traces index (1.43 files per moment there after "one half, then the other").
- No resume, no HTTP route (the server must be stopped for a store it has open), no Node or Python call.
- LangSmith: built from the one sample run in LangSmith's public docs (`crates/server/tests/samples/langsmith-run.json`), which has empty inputs and outputs; a score is the average of a run's feedback; Parquet files are not read. No Langfuse mapping: its docs list the fields of the export and show no sample line.
- A Collector binary was not run; the OTLP file format is from its README and the sample `examples/trace.json` of opentelemetry-proto.
- Each span is parsed twice. Times: not measured.

## F41. A delete alone writes nothing again, and a purge writes each live document once

**Status: BUILT, counts measured** (`results/delete-10m-user0-anu65.json`, `-user5-`, `-user4000-`, each with a `-main` file from the code before; `results/retention-10m-half*-anu65*.json`; `results/live-small-anu65-*.json`; `results/segments-10m-1k-anu65.json`; `results/stress-crash-anu65-disk.json`, `-os.json`; `crates/core/tests/purge.rs`). **Times: NOT MEASURED** (ANU-63). Date: 2026-11-30. Ticket ANU-65. Decision D56. One machine, one 10 M store (a copy for each run), made-up text.

**What was wrong (F37).** After a delete of a small share of every segment, the merge rule wrote most of the store again, at once and without being asked. The finished segments of a bulk load are only 0.11 to 0.84% over half the size cap, and the rule counted live documents: a small delete made them "open" again.

**What changed.**
- **The rule (span index).** A segment is open when its live documents are at most half the cap AND (all its documents are at most half the cap OR more than a third of it is dead). So a finished segment stays finished until a third of it is deleted.
- **The purge.** It asks the merge rule which neighbours it would join after the purge (`CappedMerges::purge_plan`, the rule's own code run again and again until it has no more merge), and writes each such group once. Before, a segment that came out small was written alone and then written a second time in a merge. A second round (each segment alone) stays for the case that a merge got there first.

**Counts** (span documents; the code before against the new code):

| | Before | New |
|---|---|---|
| Delete of a user with 5% of the spans: written again by the rule after the delete | 8,201,035 | 0 |
| ... written by the purge | 1,298,932 | 9,499,967 |
| ... written by the rule after the purge | 0 | 0 |
| Delete of a user with 0.54%: written again by the rule after the delete | 4,289,522 | 0 |
| ... written by the purge | 5,656,502 | 9,946,024 |
| Delete of a user with 799 spans: after the delete / the purge | 0 / 9,981,363 | 0 / 9,981,363 |
| Retention, half of the store in 15 steps, and in one drop: written again by merges | 0 | 0 |
| A fresh 10 M load: span / traces segments | 12 / 15 | 12 / 15, the same sizes |
| Live scenario on `small`: span / traces segments at the end | 12 / 14 | 12 / 14 |

- After every purge: 0 dead documents in both indexes, and the same segment list and bytes as with the code before.
- Segments that cover one moment: 1.001 (spans) and 0.999 (traces) at every point of every delete run; 1.0 after both retention runs.
- With the fix of the rule alone (no change of the purge), the purge of the 5% delete wrote 15.7 M documents: that is why both changed together.

**What a user gets.** A delete is cheap again: it marks the data and writes nothing more. The costly part (the bytes leave the disk) happens only in `purge_deleted`, when the caller asks for it. **Delete plus purge costs as much as before** (9,499,967 documents for the 5% user in both): one user is in almost every file, so the purge still writes about the whole store (F37).

**Tests.** 5 new tests in `merge.rs`, 2 in `tests/purge.rs` (one forces the lost race with a pause switch and reaches the second round every time). Crash test with deletes and purges, 30 kills each: `disk` 992 accepted writes, `os` 1,763, 0 lost. 10 planted bugs, each failed a test (the old rule; a plan with twice the cap; a plan with no walls; clean documents counted as removed; round 2 skipped; a plan that asks the rule once only; a clean neighbour left out; a held segment not in the plan; a plan that joins every pair that fits; the new rule also in the traces index). One of them passed at first, and got a test of its own (`a_purge_plans_the_second_step_too`).

**A test that failed by chance, fixed.** `the_bytes_are_gone_after_a_purge` failed 2 times in 12 runs: its secret words came from the process id, and LZ4 writes a repeat of four bytes as a pointer, so the raw search of the files did not find such a word. The words are fixed now and have no repeat; 12 of 12 runs pass.

**Limits.**
- No times. The purge now does bigger merges; its peak memory was 379 MB against 362 MB before (one run each).
- The traces index keeps the old rule. With the new rule the live scenario ended with 21 traces segments against 14 (two runs each): its cap is a share of the live documents, so a delete moves the line. A delete that is not spread evenly can still open traces segments; they are small; not counted.
- A segment written alone in round 2 can still be joined by the rule after. Rare; not counted.
- The live scenario's merge counts move by about 12% between two runs of the same code; no difference between before and new was seen (6,045,465 and 6,791,937 before; 6,565,387 and 7,231,720 new). These live runs are from the code before the last two rebases.

## F42. Scores for evals: sums of a score over time and per trace field, a score on a session, types

**Status: BUILT, answers checked** (`crates/core/tests/scores.rs`, the model test, `testdata/query-examples.json`, `results/stress-crash-anu45-disk.json`, `results/stress-crash-anu45-os.json`, `results/planted-bugs-anu45.jsonl`, `results/planted-bugs-anu45-first-round.jsonl`). **Times: NOT MEASURED** (ANU-63). **The size "1 M scores on 10 M traces" was not run.** Date: 2026-11-30. Ticket ANU-45. Decisions D57 to D60. One machine.

**What was wrong.** A score (a grade for a trace: a thumbs-up, the result of a test) could be written and used as a filter, and that was all. 8 of 10 products chart scores over time (`docs/MARKET.md`): "is the quality of model B better than model A this week?" had no answer in Magpie. The benchmark's Q16b said "not supported".

**What a user gets** (the same JSON in Rust, the server, Node and Python).
- **A sum of scores**: `Store::aggregate_scores`, `POST /v1/scores/aggregate`, `aggregateScores`, `aggregate_scores`. The query is `{score, traces, groupBy, thenBy, percentiles, sort, limit}`. `score` picks the scores of one name (also by value range, label, source, author, eval id, and the score's own time). `traces` is a trace filter. `groupBy` is `"all"`, a time bucket of the score's own time, a field of the trace (`model`, `userId`, `sessionId`, `name`, `tag`, `environment`, `service`), or an attribute of the root span. A row has `count`, `avg`, `percentiles` and `labels` (a count per label).
- **A score on a session**: `sessionId` in a score, `Store::get_session_scores`, `GET /v1/sessions/:id/scores`.
- **Types**: `number`, `boolean`, `category`. The average of a boolean is the pass rate (3 of 4 true: 0.75). A category has no average: it gives counts per label.
- **Who gave it**: `authorId`, and `evalId` for the run or the config of an evaluator.
- Two groups are compared with two calls (`"traces": {"root": {"attributes": {"experiment": "A"}}}`, then `"B"`).

**How the group by a trace field works (D58).** It is a join when the query runs: nothing of the trace is copied onto a score. So a score that came before its trace, or before a change of the trace, is in the group that the trace has now. What a query reads, from the code (not run at this size): for 1,000,000 scores, the per-day sum reads 1,000,000 score documents (columns only); a group by user, session or name reads also 1,000,000 summaries; a group by a root attribute reads also the span lists of those traces. Memory: about 32 bytes per matching score plus each trace id.

**Scores and deletes.** `delete_session` removes the traces, their scores and the scores on the session. A delete or a drop that removes the last trace of a session removes the scores on it. `delete_trace` of one trace leaves the scores of its session.

**Tests.**
- Six examples worked out by hand (`tests/scores.rs`) and, with other data, in the shared examples that the server, Node and Python run.
- The model test's reference has the rules (`State::score_groups`); it counts 16 shapes of score sums and fails if one is below 1%.
- **21 planted bugs, one at a time: each fails a hand test and the model test.** In the first round 4 of them passed the model test and 3 passed the hand tests; the generator and the hand tests were made stronger, then all 21 ran again. Both rounds ran before the last rebases.
- Crash test with scores on sessions, 20 kills each: `disk` and `os`, 0 writes lost; 150 and 235 session scores removed through deletes and drops.
- Q16b of the benchmark is a real check: on `dev`, 7 days and 13 scores, equal to the truth file.
- `magpie-scale scores` (20,000 scores on 25,878 traces): 6 of 6 checks.
- Schema 8: a store of schema 7 or older is refused with a clear message. Old write logs and old export files load.

**Limits.**
- **No saved sums for scores**: each query reads every matching score, and holds them in memory until the groups are made. The time at 1 M scores is open.
- A writer that starts to send `authorId` gets a second score next to the old one without an author (the author is part of the key).
- A score on a session is in the `null` group of a group by `sessionId`: it has no trace.
- Day buckets are UTC days.
- Not built: a run id and an item id on a trace with a join of two runs by item (what "experiments" need); a feed of new traces for evaluators; a text type; a history of changes; a score config object.
- Times: not measured.

## F43. A purge next to writes failed by chance: the list of segments on disk is behind for a moment

**Status: FIXED, cause shown** (`crates/core/tests/purge.rs`, test `a_purge_next_to_a_slow_meta_save`). Date: 2026-11-30. Ticket ANU-66. One machine.

**What was seen.** The test `deletes_and_purges_race_with_writes` failed sometimes: `purge_deleted` returned "segment ... could not be written again; its deleted documents are still on disk". 1 of 16 runs on the code before F41, 1 of 40 and 1 of 46 after (counts of the helper of ANU-45), and once in the test run before the merge of F42. No data was lost and no answer was wrong: the purge said that it failed, and a second call did the work.

**Cause.** When a merge ends, Tantivy takes the old segments out of its list in memory first and saves `meta.json` after, in one step of its updater thread (`SegmentUpdater::end_merge`). The save waits for the drive. In between, the file on disk still names a segment that is gone. The second round of the purge and its last check read the segments from that file:
1. The round planned a merge of the gone segment. Tantivy refused it at once ("segments that are not all uncommitted or committed").
2. The last check, a moment later and still before the save, saw the segment in the file: "could not be written again".

There was a second, quieter effect of the same gap: the plan of round 2 could miss the new segment of the merge that had just ended. If that merge began before the purge's commit, its segment holds deleted documents, and the purge then returned with `segments_with_deleted` above 0.

**How the cause was shown.** The error now says why the merge failed: the failed run printed step 1. A switch makes every save of `meta.json` 20 ms longer (`testing::META_SAVE_PAUSE_MS`): with it, a purge next to three writers failed in 3 of 5 runs of the old code, each with the same message.

**Fix.** Before a round after the first, and before the last check, the purge waits for the step that Tantivy's updater thread runs now (`Writer::settle`: a garbage collection is a step of the same thread, so it ends after the running one). The first round commits, which is such a step too.

**After the fix.** The test with the slow save: 20 of 20 runs pass. The whole test file `tests/delete.rs`, four copies at a time: 200 of 200 runs pass.

**Limits.** "Fails by chance" can only be shown as counts: 200 clean runs against about 1 failure in 40 before. The purge error keeps its reason text for the next time.

## F44. S3 as a mode of the server: the rules hold on a localhost MinIO

**Status: BUILT, rules checked on a localhost MinIO** (`crates/server/tests/s3.rs`, `results/s3-crash-minio.json`, `results/s3-cold-queries-minio.json`, `results/planted-bugs-anu67.jsonl`). **NOT RUN on real S3** (ANU-24). **Times: NOT MEASURED.** Date: 2026-11-30. Ticket ANU-67. Decisions D61 to D66. MinIO RELEASE.2025-10-15 on localhost, a busy machine: nothing here says how real S3 behaves.

**What was wrong.** "Keeps its data on S3" is half of what Magpie promises, and no user could turn it on: S3 was a test program (`crates/s3`, F20) and a design (`docs/S3.md`).

**What a user gets.**
- **A server that writes and uploads**: `magpie-server --dir D --s3 s3://bucket/prefix`. After a commit, at most once per upload interval (10 s), the new files go to the bucket, then a manifest (the list of the live files) that is made only if no other writer made it first.
- **A new machine**: the same command on an empty folder gets the store back from the newest manifest, then goes on as the writer.
- **Servers that only read**: `magpie-server --s3 URL --read-only --cache-dir C`. They answer the query API from the bucket through a local cache with a size limit (1 GB by default), and look for a newer manifest every 5 s.
- **Only one writer.** A second writer on the same prefix is refused while the first one's lease (60 s) is fresh. With `--s3-take-over` it takes the store; the first one then answers every write with 503 and the word "fenced", and still answers queries.
- **Cleanup**: files that no manifest of the last 30 minutes names are deleted from the bucket. A reader that needs a deleted file loads the newest manifest and runs the query once more.
- **A status route**, `GET /v1/storage`: the manifest, the last uploaded write, the fenced state, requests, bytes fetched, the cache size, hits and misses.
- The engine (`crates/core`) did not change, and the file format did not change.

**What is lost when the writer's disk is lost.** The writes since the last upload: at most the upload interval plus the upload time. The write log is on the writer's disk, not in the bucket. In the crash loop below, 315 of 894 accepted writes were lost with the disk, all of them after the last manifest. Other engines keep the log in the bucket or in a queue (`docs/MARKET.md` section 5); Magpie does not in this version.

**Tests** (8 tests with the servers as processes and a MinIO that the test starts; `MINIO_BIN=<minio> cargo test --release -p magpie-server --test s3`). The counts below are what one run printed; they change with timing from run to run (a second run on the merged code: 8 of 8 passed, 190 writes accepted and 30 lost in the kill test, 20 kills and 0 wrong stores in the crash loop). The crash loop and the cold queries have result files.
- Writer and reader: 425 writes; the reader's answers equal the writer's; 73 manifests checked, none named a missing object; page 2 of a list did not change after a refresh.
- Killed writer: 190 writes accepted, 164 in the store of the new writer, 26 lost, all after the last manifest.
- Second writer: refused; with take-over the first one is fenced.
- A folder that differs from the bucket: each rule of D64, one by one.
- Cleanup with a slow reader: the reader held an old manifest past the grace time; 1 missing object, 1 retry, 72 of 72 answers right.
- Cache limit of 1,048,576 bytes: the most seen was 1,048,627 (51 bytes are the cache's own note file).
- **Crash loop**: 20 kills of the writer at random moments; each new writer on an empty folder had exactly the first S accepted writes (S: the write number of the manifest it started from). 0 wrong stores.
- **Cold queries** (a new reader, an empty cache; counts, no times): a store of 11,947,869 bytes in 25 files, 256 KB blocks. Open: 27 requests, 889,798 bytes. First word count: 6 requests, 6,553,600 bytes. Second run of each of 10 queries: 0 requests. The store is too small to say what a large one costs.
- **12 planted bugs, each made a test fail** (manifest before its files; no "only if not there" on the manifest; cleanup ignores the grace time; restore takes an older manifest; no retry after a missing file; lease never checked; delete files not uploaded; cache never evicts; an idle writer does not renew; a fenced writer accepts writes; folder not checked against the bucket; an older folder becomes the writer). The run with no bug passed 8 of 8.

**Limits.**
- **Not run on real S3**: speed, cost, error answers, and the 409 answer for two conditional writes at once are unknown.
- Not with tenants: `--s3` with `--tenants-dir` is refused (D66).
- Not tested: files above 10 MB (multipart uploads), `--retention` with `--s3`, a missing file in the middle of an export, many readers at once, the memory of a reader.
- The lease and the cleanup compare the bucket's object time with the local clock. A clock that is wrong by more than the lease breaks the lease check, not the fencing.
- A network that is down for longer than the lease lets another writer start. The first one is fenced when the network is back; its writes of that time stay on its disk only.
- A first upload of a big store blocks the start. Cleanup lists every object of the prefix each run, and shares one thread with the uploads.
- Not built: the write log in the bucket; one packed object per segment for a faster open; upload of merged segments only.

## F45. A big trace written in small batches: the work of a batch no longer grows with the trace

**Status: PROVEN by counts** (`results/bigtrace-work-before.json`, `results/bigtrace-work-after.json`, command `cargo run --release -p magpie-stress -- bigtrace-work --tag <name>`; `crates/core/tests/bigtrace_work.rs`; `results/planted-bugs-anu64.jsonl`; `results/stress-crash-anu64-*.json`). **Times: NOT MEASURED** (ANU-63). Date: 2026-11-30. Ticket ANU-64. Decisions D67, D68. One machine, made-up spans, one trace alone in a store.

**What was wrong.** F35: the write of a 100,000-span trace in batches of 100 grew much faster than its span count. The cause, now counted: each `upsert` compared its span with every span that the trace had, and each commit passed over all spans of the trace three times and made the summary from all of them. For a trace of N spans in small batches that is work in the order of N x N. An agent that runs for hours makes such a trace.

**Counts**, one trace of 100,000 spans in batches of 100, a commit per batch. The last batch, before and after:

| | Span facts looked at by `upsert` | Passed over at the commit | Summarized |
|---|---|---|---|
| `write` | 0 → 0 | 299,700 → 100 | 100,000 → 0 |
| `upsert` | 9,994,950 → 5,050 | 299,700 → 100 | 100,000 → 0 |
| `upsert`, every 4th span twice (as F35) | 12,493,975 → 7,875 | 299,700 → 150 | 100,000 → 0 |

The whole run by `upsert`: 4,999,950,000 → 5,079,700 looked at; 149,850,000 → 100,000 passed over; 50,050,000 → 556 summarized. The first batch is the same before and after. Every run checked the summary of the trace and its session row before it counted.

**How (D67).** A trace with 256 spans or more keeps two things in the writer: the places of its spans by span id (so an `upsert` finds the old version at once), and a running summary that a commit moves by the spans that went and came. Sums are kept in 128 bits; each smallest or largest value is kept with the number of spans that have it; when the only span with such a value goes and no new span takes its place, the summary is made again from all spans. A smaller trace is as before. The file format did not change.

**An older fault, found by a planted bug (D68).** When the writer thread ended by a panic, a caller that waited for room in the queue waited for ever. Now the store is marked as failed and the callers get an error (test `a_writer_that_panics_fails_the_callers`).

**Memory.** The cache holds more per span: 477 bytes against 372 in the count files (100,000 spans), 442 against 417 in the `cache_memory` test (spans with short ids and names). For 100,000 spans that is 44 to 48 MB.

**Tests.**
- `tests/bigtrace_work.rs` fails on the old code: the last batch cost 33 times the second.
- Two random tests compare the running summary with the summary made from all spans (9,002 upserts), and the new span list with a plain list.
- The model test has a new part, `model_big_traces`, with replaces aimed at the root, the earliest start, the latest end, the first token, the user and the session; it fails when a shape is made fewer than 12 times. The model tests take a trace as big from 1, 6 or 256 spans, by seed.
- 18 planted bugs, each caught. One of them is caught by the unit test and two model tests but not by `model_big_traces` with its 8 queries per commit (with 24 it is).
- Crash test, 20 kills, four runs (two of them with every trace taken as a big one): 0 accepted writes lost.

**Limits.**
- **OPEN: the peak memory of the process went up** in the write step of F35 for 100,000 spans: 122 to 125 MB against 98 to 106 MB with the old code (three runs each, a busy machine). The cache explains 2.5 MB of that. The same run with a pause of 300 ms after each commit peaked lower than the old code (173 against 185 MB, small spans). Likely merges that overlap a faster writer; not proven. Measure on a quiet machine.
- **Not timed**: the write of a big trace, and the ingest of small traces (their summary now goes through the same code at each commit).
- A trace with more spans than the cache holds (`trace_cache_spans`, 500,000 by default) is read back from the index at each commit, as before.
- An `upsert` of the root with a later start makes the summary again from all spans, as before.
- OPEN, older than this change: a 30,000-span trace that does not fit a small cache ended at 421 to 515 MB of process memory. Not explained.

## F46. Disk space: where the bytes go, what settings give, what they cost, and what repeats would give

**Status: MEASURED** for bytes (`results/disk-parts-*.json`, `results/disk-settings-*.json`, `results/disk-index-options-*.json`, `results/disk-repeats-*.json`) and for times (`results/anu69-timed/`: 5 settings x 4 data sets and the live scenario, two rounds back to back, AC power, a quiet machine, every answer checked). **ESTIMATES**, and marked so, for the sizes "with pieces". Date: 2026-12-01. Ticket ANU-69. Decisions D69, D70. One machine.

**What was wrong.** In our own comparison on the `heavy` data set, Magpie needs 0.722 of the raw size; OpenObserve 0.33, ClickHouse with a text index 0.39, Quickwit 0.41 (`docs/MARKET.md` section 5). Disk is money for a user. The goal is to be the smallest, not to get close.

**1. Where the bytes go** (share of raw, today's settings: zstd level 3, blocks of 16,384 bytes).

| Part | heavy | small | real-swe-smith | real-wildchat |
|---|---|---|---|---|
| The stored spans (to give the text back) | 42.1% | 23.2% | 18.7% | 31.8% |
| The lists "word -> spans" | 11.7% | 15.1% | 7.4% | 14.2% |
| The place of each word (for phrases) | 18.0% | 8.8% | 14.9% | 17.2% |
| Word lists, columns, the traces index, the rest | 0.4% | 7.1% | 2.7% | 9.9% |
| **Total** | **0.722** | **0.542** | **0.437** | **0.732** |

**2. Settings** (the stored spans packed in other ways; 23 settings tried, all in `results/disk-settings-*.json`; the ones below are also real loads that passed every check).

| Setting | heavy | small | real-swe-smith | real-wildchat |
|---|---|---|---|---|
| zstd 3, 16 KB blocks (today) | 0.722 | 0.542 | 0.437 | 0.732 |
| zstd 3, 256 KB blocks | 0.496 | 0.481 | 0.356 | 0.669 |
| zstd 9, 256 KB blocks | 0.487 | 0.470 | 0.346 | 0.653 |
| zstd 3, 1 MB blocks | 0.426 | 0.467 | 0.343 | 0.649 |
| zstd 8, 1,000,000 bytes (what Quickwit 0.9.3 sets) | 0.419 | 0.457 | 0.333 | 0.632 |
| **zstd 9, 1 MB blocks** | **0.418** | **0.457** | **0.332** | **0.631** |
| zstd 9, 4 MB blocks | 0.395 | 0.447 | 0.325 | 0.616 |

The block size is the lever; the level adds about 1 point. With Quickwit's two settings Magpie is at 0.419 on `heavy`, where Quickwit is at 0.413: 98% of the gap to Quickwit was these two settings. **Settings alone do not go under OpenObserve's 0.33**: the word index alone is 30% of raw on `heavy`.

**3. What the settings cost in time** (warm median in ms, the two rounds; `results/anu69-timed/`).

| | zstd 3, 16 KB (today) | zstd 3, 256 KB | zstd 9, 1 MB |
|---|---|---|---|
| Load, spans per s: heavy | 2,687 / 2,830 | 2,867 / 2,890 | 2,724 / 2,809 |
| Load: small | 52,196 / 53,086 | 51,477 / 51,730 | 50,409 / 51,223 |
| Load: real-swe-smith | 29,496 / 29,729 | 31,468 / 31,647 | 30,828 / 31,300 |
| Live writes, upserts per s (small) | 20,114 / 19,435 | 20,048 / 20,368 | 18,243 / 19,771 |
| Find a word (Q1), heavy | 0.006 / 0.006 | 0.005 / 0.005 | 0.006 / 0.005 |
| Find a phrase (Q3), heavy | 0.027 / 0.027 | 0.025 / 0.024 | 0.025 / 0.024 |
| Question on a whole trace (Q7), heavy | 0.485 / 0.490 | 0.480 / 0.472 | 0.475 / 0.475 |
| **Fetch one trace (Q4)**: heavy | 0.064 / 0.066 | 0.068 / 0.069 | **0.342 / 0.340** |
| Fetch one trace: small | 0.011 / 0.011 | 0.098 / 0.097 | **0.296 / 0.295** |
| Fetch one trace: real-wildchat | 0.005 / 0.005 | 0.005 / 0.005 | **0.471 / 0.467** |
| **A list of 50 with previews (Q13)**: heavy | 0.774 / 0.757 | 0.737 / 0.741 | **13.2 / 13.5** |
| A list of 50 with previews: small | 1.12 / 1.06 | 8.72 / 8.68 | **26.6 / 27.1** |
| Peak memory of the load (heavy), MB | 1,211 / 1,205 | 956 / 946 | 896 / 879 |

- Load speed, live writes, searches, questions on whole traces and sums do not change (inside the spread of two rounds).
- A fetch of one trace is 5 to 90 times slower with 1 MB blocks, and still under half a millisecond.
- **A list with previews is 17 to 25 times slower with 1 MB blocks** (1 ms to 13 to 27 ms): each row reads its preview from a stored span, so each row unpacks a whole block. This is the cost that matters: the list of traces is the most used page of a trace tool.

**4. What repeats would give** (`magpie-bench repeats`; chunks of about 1 KB cut by content).

| Share of the text that is a repeat | heavy | real-swe-smith | real-wildchat | swe-smith with the full history in each model call (a what-if that the tool builds) |
|---|---|---|---|---|
| Whole messages | 1.6% | 24.2% | 17.9% | 1.2% |
| Chunks of about 1 KB | 72.2% | 53.3% | 23.0% | 93.4% |

Estimates of the whole store if each different chunk is stored and indexed once (from the counts above, with zstd 9 and 256 KB blocks; not built): `heavy` about 0.21, `real-swe-smith` about 0.24, `real-wildchat` 0.63 (no gain: chat data with no history), full history about 0.04 (against about 0.41 today, also an estimate).

**What we take from it.**
1. The default stays (zstd 3, 16 KB) until previews no longer read the stored spans (ANU-71). After that, zstd 9 with 1 MB blocks is the candidate default: a tie with Quickwit on `heavy` with no slower list.
2. Under 0.33 needs the design change: store and index a repeated piece once, with phrases that cross pieces and deletes that remove the text (ANU-72). It is the only measured way there that keeps phrase search.
3. Both settings are reachable now: `Options::docstore_block_bytes` and `Options::compression` (Rust), `docstoreBlockBytes` (Node), `docstore_block_bytes` (Python). A writer applies them at each open, for the files it writes; old files stay readable (D69).

**Corrections.** (1) The brief said the made-up text has few repeats: 72% of it repeats inside its trace. (2) In `real-swe-smith` a model call holds only the new messages, so this data set shows fewer repeats than real instrumentation gives. (3) Word positions and counts cost 10 to 21 points of raw; a words-only index would save them and lose fast phrase search: not done.

**Limits.** One machine. The rivals were not run again: their numbers are from the old runs (ANU-70), and none was run on the two real data sets. The "with pieces" numbers are estimates. A list with previews of 50 spans from 50 blocks, `export`, and a 10 M run were not timed with the new settings.

## F47. Real traces as instrumentation records them (LMCache agentic traces)

**Status: MEASURED** for bytes and counts (`results/disk-repeats-real-lmcache.json`, `results/disk-repeats-real-lmcache-new.json`, `results/disk-parts-real-lmcache*.json`; how to make the data again: `bench/real/README.md`). **No times.** Date: 2026-12-01. Ticket ANU-72. One machine. The rivals were not run on this data.

**Why.** In `real-swe-smith` a model call holds only the new messages, and F46 had to build the "full history" form with a tool. `sammshen/lmcache-agentic-traces` (CC BY 4.0, not gated; found by the research of `docs/market/7-agent-trace-data.md`) has one row per model call with the whole message list that was sent: 767 sessions and 24,880 calls (counted; the card says 787 and 24,881) from OpenHands on SWE-bench, Inspect AI on GAIA, and WildClaw; 4 models. `bench/real/convert.mjs lmcache` makes two data sets from the same rows, with the same spans: `real-lmcache` (as recorded, 2.53 GB) and `real-lmcache-new` (only the new messages of each call, 0.18 GB). All 8 checks pass on both, with today's settings and with zstd 9 and 1 MB blocks. `bench/real/check-lmcache.mjs` compares both data sets with the raw rows and failed on each of 4 planted bugs.

| | As recorded | New messages only |
|---|---|---|
| Raw bytes | 2,525,562,750 | 178,414,275 |
| Text that is a repeat, chunks of about 1 KB | 95.7% (94.1% from an earlier span of the trace, 1.6% only from another trace) | 49.5% (25.4%, 23.9%) |
| Text that is a repeat, lines | 98.2% | 75.0% |
| Store against raw, today (zstd 3, 16 KB blocks) | 0.495 | 0.506 |
| Store against raw, zstd 9, 1 MB blocks | 0.270 | 0.378 |
| Store bytes, today | 1,249,183,116 | 90,235,625 |
| Store bytes, zstd 9, 1 MB blocks | 680,842,531 | 67,373,979 |

**What it says.**
1. **Recording the whole history costs 14.2 times the raw bytes, and 13.8 times the disk today** (10.1 times with zstd 9 and 1 MB blocks), for the same 767 runs. A user who turns on full prompt capture pays that.
2. **The what-if of F46 was right**: it gave 93.4% repeated chunks for swe-smith with the full history; real recorded data gives 95.7%.
3. **With big blocks the stored text is almost free: 3.0% of raw** (25.5% today): the packer sees the repeats inside a 1 MB block. **The word positions are then 79% of the store** (21.4% of raw with both settings; 353.6 M positions). Settings cannot go lower: the index holds every copy of a word.
4. If each different chunk were indexed once, the positions would be 14.8 M, 4.2% of today's (`results/disk-repeats-real-lmcache.json`). That is the room that ANU-72 goes after. The size of a whole store with pieces on this data is not estimated here; step 1 of ANU-72 measures it.

**Limits.** The data set selects long runs (at least 5 turns and 10,000 tokens), so its repeat share is higher than in a mix of real traffic. These are benchmark runs, not production: 87% of the sessions are SWE-bench coding tasks; at most 50 calls per session. 2,548 of 24,880 calls have no output text (the reply is not a field: it is taken from the next call's input), and no trace has its final answer. Dates, users and the length of a call are made up; the gaps between calls are real. The text form of a message (`role: text`) is ours; a tracer that stores JSON writes more bytes. The two data sets hold the same runs: they are not two independent measurements. 94 sessions are GAIA tasks, and GAIA itself is gated on Hugging Face: nothing of the data is in the repo or passed on.

## F48. Pieces, measured on a throw-away index: 10 to 14 times smaller on real agent traces, and a word search does more work

**Status: MEASURED** for bytes and counts (`results/pieces-real-*.json`, table: `results/pieces-real-TABLES.md`; other shapes: `results/pieces-variant-*.json`; planted bugs: `results/pieces-planted-bugs.jsonl`). **Not built in the store. No times.** Date: 2026-12-01. Ticket ANU-72, step 1 of `docs/DESIGN-PIECES.md`. One machine.

**What was done.** `magpie-bench pieces` cuts each long text into pieces of about 1 KB by the rules of the design, with the store's own tokenizer and schema, and builds a throw-away Tantivy index: a piece is kept once for each trace and hour, and a span keeps the numbers of its pieces. It then runs searches by the two steps of the design and checks every answer. The store did not change. Run it again: `bench/magpie/pieces.sh <data set> [full-history]`, then `node bench/magpie/pieces-table.mjs > results/pieces-real-TABLES.md`.

**Sizes** (store bytes against raw bytes).

| Data set | Today (zstd 3, 16 KB) | Strong packing only (zstd 9, 1 MB) | Pieces, blocks as today | Pieces with the strong packing |
|---|---|---|---|---|
| `heavy` | 0.722 | 0.418 | **0.215** | **0.176** |
| `small` | 0.542 | 0.457 | 0.448 | 0.394 |
| `real-swe-smith` (new messages only) | 0.437 | 0.332 | 0.348 | 0.277 |
| `real-wildchat` (chat, no history) | 0.732 | 0.631 | 0.693 | 0.605 |
| **`real-lmcache`** (real agent runs, the whole history in each call) | 0.495 | 0.270 | **0.036** | **0.027** |
| `real-lmcache-new` (the same runs, new messages only) | 0.506 | 0.378 | 0.440 | 0.329 |

- On `heavy`, pieces with today's small blocks (0.215) are under every rival of the old runs (OpenObserve 0.33, ClickHouse 0.39, Quickwit 0.41). The rivals were not run again, and not on the real data sets.
- On real agent runs as recorded, the store is 14 times smaller than today (0.495 to 0.036) and 10 times smaller than the strong packing alone (0.270 to 0.027). `real-lmcache` with pieces is 91 MB; the same runs with only the new messages are 90 MB in today's store: recording the whole history then costs about what recording the new messages costs today.
- Where text does not repeat inside a trace (chat data), pieces give 3 to 4 points.
- The estimates of the design were within 2.0 points of the real bytes.

**The checks.**
- **The cut keeps every word and every position**: 0 of 5,099,888 texts differ.
- **Answers**: 4,308 needle runs (the benchmark's Q1, Q2, Q3, Q12 and 300 words and phrases of each data set), each compared as a set of span ids with a scan of the raw texts: 0 differences. 72 to 109 phrase needles per data set have a match over a border between two pieces, and 15 to 25 over two borders or more.
- A merge of segments keeps the order of the values of a number column (read in the Tantivy code, and tested: 181 segments to 19).
- 9 planted bugs (5 in the search, 1 in the recipe, 3 in the cutter): all caught.

**What it costs: search work** (counted steps, pieces against today; not times).

| Kind of search | `heavy` | `real-swe-smith` | `real-wildchat` | `real-lmcache` |
|---|---|---|---|---|
| A rare word | x163 | x82 | x15 | x66 |
| A common word | x46 | x25 | x8.1 | x56 |
| A word in most spans | x20 | x6.1 | x3.3 | x21 |
| A phrase inside a piece | x0.17 | x3.3 | x2.9 | x0.13 |
| A phrase over a border | x0.90 | x3.9 | x3.3 | x0.10 |

- **A word search does 8 to 163 times more steps.** The design had counted less: it left out that the list of a trace also holds its pieces, and that each span's recipe has 5 to 21 values to read. A rare word is still a small number of steps in total (it was tiny before).
- **A phrase search gets cheaper where text repeats** (positions are read once per piece) and costs 3 to 4 times more where it does not.
- One bad case: a phrase of 48 words that starts with a very common word cost 1.1 M steps against 1,108.
- Two changes would cut the word work by up to half (computed from the counts, not run): the trace term of pieces and of spans in two fields; and finding a border from the rarest word of a phrase.

**What we take from it.** The design goes on (every stop rule of step 1 holds). The open risk is the time of a word search. So before the store changes, the bench gets the two changes above and a timing mode, and the main session times word and phrase searches with pieces against today on a quiet machine. The stop rule of the design stays: a word or a phrase search more than 3 times slower stops the default.

**Limits.** No time was measured. The write path (finding repeats while writing, upserts, deletes, drops, crash) is not built or tested. The control index of the bench differs from the real store by up to 1.3 points (fewer segments). `real-lmcache` selects long runs (F47). The needles of the real data sets are written as a hash in the result files (`bench/magpie/pieces-scrub.mjs`): a needle is real text.

## F49. Previews from the trace summaries: a list of traces reads no stored span

**Status: BUILT, answers checked, reads and bytes counted** (`crates/core/tests/previews.rs`, the model test, `results/page-reads-*-anu71.json`, `results/disk-parts-*-anu71.json`, `results/planted-bugs-anu71.jsonl`, `results/stress-crash-anu71-disk.json`, `-os.json`). **Times: see F50 when it is there; none here.** Date: 2026-12-01. Ticket ANU-71. Decisions D71 to D73. One machine.

**What was wrong (F46).** Strong packing in big blocks takes the store to a tie with Quickwit, but a list of 50 traces or sessions with previews then got 17 to 25 times slower: each row read its preview from a stored span, and each read unpacked a whole block.

**What changed.**
- A trace summary keeps the first 200 characters of the input and of the output of its trace. The rule that picks the span (the root, or else another span) is in one place, `trace::Running` (D71, in place of D33).
- A list of traces that asks for up to 200 characters reads no stored span. With more, it reads the stored span only for a text that is longer than the kept part.
- A session row keeps no text: the list reads the summaries of the first and the last trace of the session.
- The traces index keeps small doc store blocks (16,384 bytes, zstd level 3) whatever the span index uses (D72).
- A page of spans reads its stored spans in the order of the doc store, so each block is unpacked once (D73).
- The file format changes: schema 9. A store of schema 8 is refused with a clear message; there is no upgrade in place.

**Counted reads, one page of 50 rows with previews.**

| Page | Stored spans read before | After | Summaries read after |
|---|---|---|---|
| Traces (`dev`, `small`, `heavy`) | 50 | **0** | 50 |
| Sessions, `small` | 98 | **0** | 98 |
| Sessions, `heavy` | 63 | **0** | 63 |
| Spans (a page of search results) | 50 | 50 | 0 |

MB to unpack when no block is in the cache:

| Page | Data | Before, 16 KB blocks | Before, 1 MB blocks | After, any span block size |
|---|---|---|---|---|
| Traces | `small` | 0.87 | 51.3 | 0.82 |
| Traces | `heavy` | 1.26 | 54.2 | 0.79 |
| Sessions | `small` | 1.68 | 69.1 | 1.28 |
| Sessions | `heavy` | 1.62 | 65.3 | 0.39 |
| Spans | `small` | 0.42 | 20.9 | the same as before |
| Spans | `heavy` | 4.7 | 18.4 | the same as before |

**What it costs on disk** (default settings): `heavy` +0.04% of raw, `real-swe-smith` +0.02%, `small` +1.56%, `real-wildchat` +3.42%. The cost is about 200 to 260 bytes per trace, so data with many short traces (chat) pays most.

**Tests.** The model test checks after every commit that each kept preview and each session row equals the reference, also with 201 characters, and that the first two read 0 stored spans; it counts 12 preview shapes. 18 planted bugs, all caught; the 17 planted bugs of F45 planted again, all caught (`results/planted-bugs-anu64-after-anu71.jsonl`). Crash test, 20 kills each with `disk` and `os`: 0 accepted writes lost. Two new benchmark checks: Q22 (a page of 50 search results with previews) and Q23 (a page of 50 traces with previews). The shared examples have cases at 199, 200, 201 and 1,000 characters.

**Limits.**
- **A page of search results with previews is not fixed**: it still reads one stored span per row, 16 to 23 MB to unpack at 1 MB blocks. Reading the rows of one block together is done; what is left needs a choice (for example 256 KB blocks: 5 to 9 MB).
- A commit reads one stored span for a trace that the writer does not remember when its preview span is old (after a restart, in a repair, for a trace cut by a drop). With 1 MB blocks each such read unpacks a block.
- No upgrade from schema 8.
- Times: not in this section.

## F50. The default packing is now zstd level 9 in 1 MB blocks: 9 to 42% less disk, the same write speed, two reads cost more

**Status: MEASURED and BUILT** (`results/anu71-timed/round{1,2}/{old,new}/*.json`, script and order of the runs: `results/anu71-timed/run.sh`, `run.log`). Date: 2026-12-01. Tickets ANU-71, ANU-69. Decision D74. One machine, AC power, nothing else running, two rounds back to back, every answer checked (0 wrong).

**What was run.** `bench/magpie/run.sh` on four data sets with the code before ANU-71 (`fbd84a2`, "old") and after it (`26e82e4`, "new"), and the new code with three settings of the stored spans: zstd 3 in 16 KB blocks (the default until now), zstd 3 in 256 KB blocks, zstd 9 in 1 MB blocks. Then the live scenario on `small`.

**Disk (store bytes / raw bytes) and load (spans per second, round 1 / round 2).**

| Data set | Old, zstd 3, 16 KB | New, zstd 3, 16 KB | New, zstd 3, 256 KB | **New, zstd 9, 1 MB** | Disk saved against old | Load old | Load new, zstd 9, 1 MB |
|---|---|---|---|---|---|---|---|
| `heavy` | 0.722 | 0.723 | 0.496 | **0.418** | 42% | 2,743 / 2,748 | 2,865 / 2,854 |
| `small` | 0.542 | 0.558 | 0.496 | **0.473** | 13% | 50,610 / 53,558 | 52,412 / 52,876 |
| `real-swe-smith` | 0.437 | 0.438 | 0.356 | **0.332** | 24% | 31,363 / 31,014 | 32,184 / 32,014 |
| `real-wildchat` | 0.732 | 0.766 | 0.703 | **0.666** | 9% | 34,717 / 34,792 | 34,179 / 34,619 |
| `small`, live scenario | 0.790 / 0.791 | 0.804 / 0.799 | 0.735 / 0.738 | **0.594 / 0.587** | 25% | see below | see below |

The second column shows the price of the previews of F49 at the old settings (`small` +1.6 points, `real-wildchat` +3.4 points); the new default pays it back and more.

**Queries (warm median, ms, round 1 / round 2).** Of the 22 checks (Q1 to Q8, Q12 to Q23; the real data sets have Q1 to Q8), 20 show no difference between the settings beyond the spread of the two rounds. Two differ:

| Check | Data set | Old, zstd 3, 16 KB | New, zstd 3, 16 KB | New, zstd 3, 256 KB | **New, zstd 9, 1 MB** |
|---|---|---|---|---|---|
| Q4, one whole trace with its texts | `heavy` | 0.063 / 0.064 | 0.062 / 0.061 | 0.065 / 0.065 | **0.343 / 0.342** |
| Q4 | `small` | 0.011 / 0.011 | 0.011 / 0.010 | 0.112 / 0.097 | **0.295 / 0.298** |
| Q4 | `real-swe-smith` | 0.140 / 0.136 | 0.136 / 0.137 | 0.194 / 0.195 | **0.315 / 0.319** |
| Q4 | `real-wildchat` | 0.005 / 0.005 | 0.005 / 0.005 | 0.005 / 0.005 | **0.465 / 0.469** |
| Q22, a page of 50 search results with previews | `heavy` | not in the old code | 0.924 / 0.906 | 0.918 / 0.956 | **2.871 / 2.850** |
| Q22 | `small` | not in the old code | 0.714 / 0.725 | 2.498 / 2.467 | **6.207 / 6.188** |

Lists of traces and sessions with previews are the same at every setting, which was the aim of F49: Q23 (a page of 50 traces) 0.55 ms on `heavy` and 0.96 to 0.99 ms on `small`; Q13 (sessions) 0.54 to 0.55 ms on `heavy` (old code: 0.74) and 0.99 to 1.01 ms on `small` (old code: 1.08 / 1.12).

**Live writes** (`small`, upserts per second, round 1 / round 2): old code 20,139 / 20,475; new code with zstd 3 and 16 KB 19,236 / 18,359, with 256 KB 19,608 / 19,930, with zstd 9 and 1 MB 19,707 / 18,115. The packing shows no cost. The new code is 2 to 12% under the old code of the same round in these runs; the two rounds of one setting differ by up to 8%, so this is not settled: OPEN.

**Decision (D74).** The default of `Options` is now `compression: Zstd(9)` and `docstore_block_bytes: 1,048,576`. Disk is the measured loss of Magpie (F46, MARKET.md section 5), and this setting costs no write speed. Its price is a read of stored text: a whole trace takes 0.3 to 0.5 ms (before: 0.005 to 0.14), and a page of 50 search results with previews takes 2.9 to 6.2 ms (before: 0.7 to 0.9). A caller who needs those reads faster sets `docstore_block_bytes` back. The file format does not change (D69): a writer packs new files with the new settings, old files stay as they are until a merge with deletes writes them again.

**Where this leaves the disk comparison.** On `heavy`: Magpie 0.418; Quickwit 0.413, ClickHouse 0.39, OpenObserve 0.33 (own runs, MARKET.md section 5). Still behind all three. ANU-69 stays open; the next step is ANU-72 (F51).

**Limits.** One machine. Two rounds. The bench variant `zstd` keeps zstd 3 and 16 KB blocks, so the files `results/magpie-zstd-*.json` keep their meaning; the default is the variant `zstd9-b1048576`. The scale harness now takes the new default (`--zstd-level 9 --block-bytes 1048576`): no scale run was made with it. Not measured: memory (the peak RSS in these files counts file cache), cold reads, reads from S3 (a 1 MB block is one ranged read where 16 KB blocks were several).

## F51. Pieces, timed: phrases get faster where text repeats, a word search gets 2 to 34 times slower, so pieces as built in step 1b do not become the default

**Status: MEASURED** (times: `results/pieces-time-*.json`, table `results/pieces-time-TABLES.md`, order of the runs `results/pieces-time-run.log`; counts of step 1b: `results/pieces-1b-*.json`, table `results/pieces-1b-TABLES.md`, planted bugs `results/pieces-planted-bugs-step1b.jsonl`). **Not built in the store.** Date: 2026-12-01. Ticket ANU-72, step 1b. One machine, AC power, nothing else running, one thread.

**What step 1b changed in the search of F48** (bench only). Step 2 goes from the pieces that match to their spans through a term on the span for each piece it names (`r_piece`), or scans the recipes when those lists would be longer than 3 values for each span; a phrase over a border starts from its rarest word; one counter numbers the pieces; a column holds the length of a piece. The search is one Tantivy query (`PieceJoin`). Counted steps for a word went from 8 to 163 times today's (F48) to 2.0 to 3.6 times; a phrase over a border 0.05 to 1.36 times; the new fields cost 0.04 to 0.39 points of the raw size (`results/pieces-1b-TABLES.md`).

**Times.** `magpie-bench pieces-time` runs each needle on the control index (today's shape) and on the pieces index: one cold run, then 7 warm runs, median. Every answer of every run is compared with a scan of the raw texts: 0 wrong in 28 files. The table gives time with pieces / time today for the list of the 50 newest spans and, in brackets, for the count (round 1; round 2 is within a few percent, see the table file).

| Kind of search | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | `real-lmcache-new` | `real-lmcache` | `real-swe-smith`, full history |
|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 1.85 (3.61) | 2.62 (209) | 1.53 (71.6) | 1.77 (96.8) | 1.13 (7.35) | 1.09 (3.7) | 1.15 (6.79) |
| word: common (0.1% to 50%) | 14.3 (263) | 18.4 (153) | 17.1 (213) | 13.0 (180) | 5.05 (247) | 2.4 (70.5) | 6.4 (71.0) |
| two words | 27.5 (126) | 34.3 (132) | 32.3 (72.0) | 29.7 (119) | 14.0 (80.4) | 6.81 (43.6) | 13.4 (29.6) |
| phrase: every match inside a piece or inline | 1.83 (1.93) | 3.62 (8.71) | 2.87 (3.38) | 3.08 (5.76) | 2.51 (3.46) | **0.63 (0.54)** | **0.66 (0.62)** |
| phrase: found only over a border in some span | 1.89 (2.0) | 4.55 (8.29) | 3.27 (3.95) | 3.06 (4.59) | 3.05 (4.54) | **0.35 (0.33)** | **0.78 (0.76)** |
| phrase: 10 positions or more | 1.52 (1.51) | 4.95 (6.2) | 2.25 (2.85) | 2.78 (4.43) | 2.29 (2.67) | **0.15 (0.14)** | **0.28 (0.25)** |
| phrase: not in the data | 5.14 (5.81) | 7.25 (9.6) | 2.32 (2.37) | 3.56 (4.0) | 4.36 (5.02) | 1.56 (1.56) | 0.7 (0.67) |
| letters inside a word | 1.19 (1.19) | 3.01 (3.12) | 1.05 (1.05) | 1.15 (1.16) | 0.98 (0.97) | 0.76 (0.75) | 0.81 (0.81) |

In ms, a common word, list of spans, each needle: today 0.52 to 1.5, with pieces 1.3 to 19.5. Its count: today 0.008 to 0.10, with pieces 0.77 to 18.1.

**What it says.**
- Where each model call holds its whole history (`real-lmcache`, `real-swe-smith` with full history), a phrase search is faster with pieces than today (0.15 to 0.93 of today's time for phrases that are in the data), and the store is 8 to 14 times smaller (`results/pieces-1b-TABLES.md`, section 1). On that data today's index reads the same positions again in every span.
- A search for one word or for two words is slower on every data set: the list 2.4 to 34 times for a common word or two words, the count 29.6 to 263 times. Today such a search reads one list of spans; with pieces every search pays the step from pieces to spans.
- On data with few repeats (`small`, `real-swe-smith`, `real-wildchat`, `real-lmcache-new`) the list for a phrase is 2.3 to 7.3 times slower (the rows above), and the store is only 2 to 20% smaller (`results/pieces-1b-TABLES.md`, section 1).
- The counted steps did not predict the times: 2.0 to 3.6 times the steps for a rare or common word, 1.1 to 18 times the time of its list; for a phrase on `heavy` 0.10 to 0.42 times the steps and 1.5 to 5.1 times the time. The step count leaves out the look-up of a term in a word list, and step 2 by piece makes one for each piece that matches: for the common words of `heavy` 140,240 look-ups where today makes 384, on `small` 1,351,478 against 152 (`results/pieces-1b-TABLES.md`, section 3, last column). That is the likely cause; it was not measured apart. A count of steps must include every look-up before it is used to predict a time.
- The rule of step 1b (`auto`) picks well: forcing `scan` is up to 258 times today's time for a phrase (`small`), forcing `piece` is up to 63 times for a word in most spans.

**Decision.** The rule set before the run was: a word or phrase search more than 3 times slower than today stops pieces as the default. It is broken for a common word and for two words on all seven data sets, and for phrases on the four data sets with few repeats. (The stop rules of the design, `docs/DESIGN-PIECES.md` step 3, would not hold either.) Pieces as built in step 1b do not go into the store. The size win on agent traces with history (0.495 to 0.036) is too large to drop, so the work goes on with two changes that aim at the two losses (step 1c, in progress, no result yet):
1. the words of a span stay in a list on the span, without positions, so a word search is today's search (on `real-lmcache` today's span lists are 0.023 of the raw size, the positions 0.214: `results/disk-parts-real-lmcache-zstd9-b1048576.json`);
2. only a text that repeats goes to pieces, so data with few repeats keeps today's index and today's times.

**Limits.** The bench's indexes, not a store: no write log, no deletes, 1 to 19 segments, and on these data sets every segment covers the whole time range, so a list reads every segment today and with pieces. Warm runs only in the ratios (cold runs are in the files). One thread. `real-lmcache` and `real-lmcache-new` hold the same runs (F47): they are not two independent measurements. The data set `real-swe-smith` with full history is made by the bench from `real-swe-smith`, not recorded that way.

## F52. Pieces, step 1c: a list of words on the span makes a word search as fast as today; "pieces only for text that repeats" costs bytes; phrases stay slow where text does not repeat

**Status: MEASURED** (bytes, counted steps and checked answers: `results/pieces-1c-*.json`, table `results/pieces-1c-TABLES.md`, planted bugs `results/pieces-planted-bugs-step1c.jsonl`; times: `results/pieces-time-1c-*.json`, table `results/pieces-time-1c-TABLES.md`, script and order of the runs `results/pieces-time-1c-run.sh`, `-run.log`). **Not built in the store.** Date: 2026-12-01. Ticket ANU-72, step 1c. One machine; the times on AC power with nothing else running, one thread.

**What was tried** (bench only, each behind a switch, on the seven data sets of F51).
- **W, words per span.** Each span also has the words of its text that is in pieces, in a field with span ids only (no positions, no counts). A word search, and each one-word part of a words query, reads the span documents only.
- **The first filter of a phrase.** Before the search in the pieces, the spans that hold every word of the phrase (from W).
- **R, pieces only for text that repeats.** A long text goes to pieces only when a share of its bytes (0.25, 0.5, 0.75) is in pieces that the trace has seen before; else it stays on the span as today.

Every answer of every config equals a scan of the raw texts: 0 wrong, in the counted runs (28 indexes) and in the 21 timed files. 23 planted bugs, all caught.

**Times with W** (every long text as pieces; time with pieces / time today; a cell is `step 1b / W`; the list of the 50 newest spans, and for the count where named).

| Kind of search | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | `real-lmcache-new` | `real-lmcache` | `real-swe-smith`, full history |
|---|---|---|---|---|---|---|---|
| word: common, list | 14.3 / **1.18** | 18.4 / **1.05** | 17.1 / **1.08** | 13.0 / **1.14** | 5.0 / **1.02** | 2.4 / **1.03** | 6.4 / **1.11** |
| word: common, count | 259 / **0.88** | 153 / **0.91** | 212 / **0.86** | 175 / **0.86** | 238 / **0.96** | 69.9 / **1.07** | 66.4 / **1.00** |
| two words, list | 27.5 / **1.07** | 34.6 / **0.98** | 32.2 / **0.99** | 29.8 / **1.07** | 13.9 / **1.00** | 6.88 / **1.15** | 13.5 / **1.04** |
| word: rare, list | 1.85 / 1.74 | 2.61 / 1.02 | 1.52 / 1.08 | 1.77 / 1.08 | 1.12 / 1.05 | 1.07 / 1.05 | 1.15 / 1.09 |
| phrase: every match inside a piece or inline, list | 1.82 / 1.82 | 3.61 / 3.64 | 2.87 / 2.87 | 3.05 / 3.06 | 2.52 / 2.52 | 0.64 / 0.64 | 0.66 / 0.66 |
| phrase: not in the data, list | 5.11 / 5.08 | 7.25 / 7.25 | 2.33 / 2.35 | 3.55 / 3.54 | 4.40 / 4.33 | 1.55 / 1.55 | 0.69 / 0.69 |
| letters inside a word, list | 1.18 / 1.29 | 3.03 / 1.91 | 1.05 / 1.10 | 1.15 / 1.13 | 0.97 / 1.10 | 0.77 / 1.09 | 0.82 / 1.09 |

- **W repairs the word search**: 0.98 to 1.18 of today's time for the list of a common word or of two words, 0.86 to 1.07 for the count of a common word. Counted steps: exactly today's (x1.00 on all 28 indexes).
- One needle stands out: the one word that is in most spans of `real-wildchat`. Its count takes 0.002 ms today and 0.71 ms with W (356 times); its list 7.6 ms and 9.8 ms. One needle; not looked into.
- **W does not change a phrase**, as expected: a phrase that is in the data takes 0.15 to 0.95 of today's time where text repeats, and 1.5 to 10 times today's time on the other five data sets.
- **The filter is mixed.** It makes every phrase kind slower on `heavy`, `real-wildchat` (but one), `real-lmcache` and the full-history set (for example `heavy`, a phrase of 10 positions: 1.49 to 2.15). It helps six of seven phrase kinds on `real-lmcache-new` by 8 to 23% and one kind on `small` (three words from three texts: 10.2 to 3.24). It is off; a rule for when to use it is open.

**Bytes** (store bytes / raw bytes; zstd 9 and 1 MB blocks, today's default; `results/pieces-1c-TABLES.md` section 1).

| Data set | Today | Step 1b | W | R 0.25 | W + R 0.25 |
|---|---|---|---|---|---|
| `heavy` | 0.424 | 0.177 | **0.304** | 0.251 | 0.339 |
| `small` | 0.457 | 0.397 | 0.521 | 0.405 | 0.484 |
| `real-swe-smith` | 0.332 | 0.279 | 0.335 | 0.344 | 0.367 |
| `real-wildchat` | 0.618 | 0.608 | 0.721 | 0.649 | 0.675 |
| `real-lmcache-new` | 0.373 | 0.332 | 0.397 | 0.388 | 0.410 |
| `real-lmcache` | 0.268 | 0.028 | **0.051** | 0.037 | 0.057 |
| `real-swe-smith`, full history | 0.247 | 0.033 | **0.057** | 0.041 | 0.062 |

- With W, `heavy` is at 0.304: under the smallest rival of our own runs (OpenObserve 0.33, MARKET.md section 5; its run is older and on other code of ours, so this is not a claim yet). Real agent traces with the whole history are 4 to 5 times smaller than today.
- **W costs what today's span lists cost**: 2.3 to 12.6% of raw, because it holds the same (word, span) pairs a second time next to the lists of the pieces. So on the four data sets with few repeats W is larger than today, by 0.3 to 10.3 points.
- **R does not work.** A text that repeats is kept and indexed two times (on the span when first seen, then as pieces): 2.7 to 26.7% of the text bytes at share 0.25 (`results/pieces-1c-TABLES.md`, section 4). R alone is larger than today on three data sets, and W + R is larger than today on all four with few repeats. No share is best.

**What it says, and the next shape.** The two losses of pieces have one cause: text that is new, and that only one span has, is taken off its span. Then its words need a second list (bytes) and its phrases need the step back to the span (time). So the next shape (step 1d, not measured) keeps a new piece of text in the span that brings it, indexed with positions as today, and only a piece that an earlier span of the trace holds becomes a pointer, with its words in the W list. A store with no repeats is then today's index. The search of the pointers is the search of F51, which is faster than today where text repeats.

**Limits.** As F51: the bench's indexes, not a store; warm runs; one thread; one round. The zstd 9 bytes are the stored documents written again, not a second index (checked against step 1b: at most 0.008% of raw apart). `real-lmcache` and `real-lmcache-new` hold the same runs.

## F53. Private data is masked before the write log: no file of a store holds the original

**Status: BUILT and TESTED. Times: not measured here; they are in F55, with a change of the match loop.** Date: 2026-12-01. Ticket ANU-46, decision D77. Research: `docs/market/8-pii-masking.md`. One machine (macOS, arm64).

**What was built.**
- **One place.** `crates/core/src/mask.rs`. `Store::write`, `Store::upsert` and `Store::write_scores` mask before they make the write log record. So the log, both indexes, the trace summaries, the previews and the exports can only hold masked text. A replay of the log does not mask again and needs no policy.
- **Every door goes through it** (read in the code): Rust (`Options::mask`), Node (`mask`), Python (`mask=`), the server's OTLP ingest (HTTP and gRPC call `Store::upsert`), `POST /v1/scores`, and `magpie-server import` (`upsert` and `write_scores`). The Mastra adapter hands its options to the Node package.
- **Off by default.** `Options::mask: None`: the write path does not enter the module.
- **A policy**: rules (`builtin` or `pattern`, with `name` and `replace`) and `dropAttributes`. One JSON shape for Rust, Node, Python and the server's file. A wrong rule is an error of `open` and of the server's start; never of a write.
- **Five built-in rules**, each off until named: `email`, `credit_card` (shape, first digit 2 to 6, Luhn), `ipv4`, `phone` (`+` and 8 to 15 digits), `secret` (9 key shapes and PEM private key blocks). The patterns were written for this repo.
- **Counts, no values**: matches replaced per rule and attribute values dropped, since the store opened. `Store::mask_counts`, `maskCounts()`, `mask_counts()`, `GET /v1/mask` (read right, in `ROUTES`). A refused batch counts nothing.
- **`magpie-server --mask <file>`** (also for `import`), and **`magpie-server mask-test --mask <file>`**: text on stdin, masked text on stdout, counts on stderr, nothing stored.
- No change of the file format, of `SCHEMA_VERSION`, or of the JSON of a stored span.

**What is masked, as built:** `input`, `output`, `error`, every string value in `attributes` and in `events` (every depth, lists too), and of a score its `label` and `comment`. **Not masked:** trace id, span id, parent span id, session id, user id, `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers and booleans, and of a score its `name`, `source`, `authorId`, `evalId`. (`events` is not in the ticket's list. It is masked because the server stores the exception message of an OTLP span there as well as in `error`.)

**How a text is masked.** Each rule finds its matches on the text as it came. Overlaps: the earliest start wins, then the longest match, then the first rule of the policy. The text is written once. A JSON escape in front of a match (`\n` in text that holds JSON) is not a letter of the match and stays.

**Tests** (all run on 2026-12-01; each count is from the test output).

| Suite | Result | What is new |
|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 146 passed, 0 failed, 10 ignored | 7 unit tests in `mask.rs`: a table of 72 texts for the five rules (matches, texts that must not change, other scripts around a match, a JSON escape before a match), overlaps, start and end of the text, wrong policies, dropped paths. 4 tests in `tests/mask.rs` |
| `cargo test --release -p magpie-server` | 54 passed, 0 failed; the 8 S3 tests are skipped without a MinIO binary. With `MINIO_BIN` and `S3_TESTS=require`: 8 passed | 4 tests in `tests/mask.rs`, on the real binary. `/v1/mask` is in the list of read routes of `tests/auth.rs` |
| Node (`npm test`) | 267 passed, 0 failed | 1 test: the option, the counts, an end-to-end case |
| Python (`unittest`) | 24 passed | 1 test: the same |
| `bench/magpie/run.sh dev zstd9-b1048576` and `... live` | 22 and 8 answers right | The same with `MASK=bench/magpie/mask-10-rules.json`: 22 and 8 answers right on `dev`, 22 answers right on `small` (809,982 spans). Every rule count is 0 in the first load and in the extra load: the policy matches nothing in `dev` and `small`. `heavy`: not run. The result files of these runs are not in `results/` (a busy machine) |
| `magpie-stress crash --durability disk --n 20` | pass: 20 kills, 0 of 739 accepted writes lost | Not changed (masking is off there) |
| `cargo check --workspace --all-targets` | no warning | |

**The end-to-end test** (`crates/core/tests/mask.rs`, `nothing_private_reaches_the_store`). 14 secrets, each a word of 40 letters with no four letters twice (the rule of `tests/delete.rs`), one in each place: the input and the output of a root span, the error text, an attribute value, an attribute value in a list three levels down, a dropped attribute, an event, the comment and the label of a score, a span written with `upsert`, a stored span that `upsert` replaces, the comment of a score on a session, a sentence in a child span, a value after a JSON escape. First the control, a store with no policy: every check finds its secret there. Then the same writes with a policy:
- (a) **No search finds a secret**: words, phrase, `contains`, `prefix`, each in the text and in the error text; the attribute filters with the value as sent; a trace query with a span condition.
- (b) **No read returns one**: `get_trace`, `get_span`, `trace_spans`, the trace list and the session list with previews, `get_session`, search rows with previews, `export`, `export_scores`, `get_scores`, `get_session_scores`.
- (c) **No file of the store folder holds one**, the write log included: before the first commit, after the close, and after an open with no policy. The store is LZ4 here, so the raw search sees the stored spans (in the control it finds every secret in the log before the commit and in a file after the close).
- (d) **A stop before the commit**: a copy of the folder made while the writes are only in the log, opened with no policy. The log is applied again; the store has the masked text and no file holds a secret.
- (e) `upsert` (both cases above); the import path in the server test (`import --mask`, with a control with no policy).
- (f) **The replacement text is found**: by word, in a phrase, in the error text, and as an exact attribute value.

**The server test** (`crates/server/tests/mask.rs`) starts the real binary with `--mask`, sends an OTLP/JSON export with a secret in the prompt, the answer, an exception event, an attribute and a dropped attribute, and a score with a secret in its comment. Then 48 searches find nothing, 11 reads return no secret, the replacement texts are found, `GET /v1/mask` gives the counts (4, 3, 1, 1 and 1 dropped), and the server's own output holds no secret. Other tests: `mask-test`; six wrong policies each stop the server, the server with tenants, `import` and `mask-test`, and make no store folder.

**Planted bugs**: 20, each planted alone, all caught (`results/planted-bugs-anu46.jsonl`). The six of the ticket: masking after the log record (planted for spans and for scores), attributes skipped, scores skipped, the upsert path skipped, overlap resolved on the changed text, the Luhn check off. Thirteen more: events, the error text, the output or the label of a score skipped; dropped paths not applied; only the top level of attributes masked; the JSON escape before a match not seen; the longest match before the earliest; a refused batch counted; a wrong policy accepted at open; and the checks of the phone, address and card rules off.

**Limits.**
- **Times: not measured.** The cost of a load with a policy, per rule and per MB, is OPEN. `bench/magpie/run.sh` takes `MASK=<file>` for that (`bench/magpie/mask-10-rules.json`: the five built-in rules and five regexes). The code makes one pass over each text per rule.
- **The built-in rules are narrow, and they are not a proof that no private data is stored.** What a rule does not match is stored as it came. No rule finds names of people. `phone` needs a `+`. `email` is ASCII only. `secret` knows the shapes in its list only. The table of what each rule finds and does not find: `crates/server/README.md`, "Masking".
- **Known wrong matches**: a file name like `logo@2x.png` (email); a version number of four parts like `1.2.3.4` (ipv4); a number of 13 to 19 digits that starts with 2 to 6 and passes Luhn by chance, 1 in 10 (credit_card). How often these come in real traces: not measured.
- **A value with a JSON escape inside it is not found** (`bob\u0040example.com`): text that holds JSON is masked as text, with no parse. Tested (`a_json_escape_inside_a_value_hides_it`).
- **Not masked on purpose**: ids, names, tags and keys (the list above). A user id that is an email address is stored.
- **Old data is not masked.** A new policy changes new writes only.
- **Queries are not masked.** A delete by a filter with a text is in the write log until its commit.
- **One policy for all tenants** in the server. A policy per tenant: planned, not built.
- **The counts are in memory**: they start at 0 at each open (in the server also when a tenant's store was closed and opened again).
- A replacement must not be empty, and it is put in as it is (no `$1`). No hash in place of a value: two different values give the same replacement.
- The "no file" proof is a search for raw bytes. It sees the write log, the columns and LZ4 stored spans. It does not see a word in a term dictionary (an FST) or in zstd blocks: for those the proof is that no search finds the secret and no read returns it. It cannot show that the drive has no old block (nothing unmasked was ever written, so there is none to look for).
- The S3 mode was not tested with a mask (the uploader copies the files of the store, which hold masked text only).
- "The 10-rule policy matches nothing" was checked on the `dev` and `small` profiles only. A result file of a run with `MASK` holds the counts per rule (`mask`, and `extra.mask` for the extra load): read them before you compare its answers or its times with a run with no mask.

## F54. Pieces, step 1d: new text stays in its span and repeats are pointers. Smaller than today on every data set, a word search as fast as today, phrases still 1.5 to 10 times slower where text does not repeat

**Status: MEASURED** (bytes, texts read back, counted steps and checked answers: `results/pieces-1d-*.json`, table `results/pieces-1d-TABLES.md`, planted bugs `results/pieces-planted-bugs-step1d.jsonl`; times: `results/pieces-time-1d-*.json`, table `results/pieces-time-1d-TABLES.md`, script and order of the runs `results/pieces-time-1d-and-mask-run.sh`, `-run.log`). **Not built in the store.** Date: 2026-12-01. Ticket ANU-72, step 1d. One machine; the times on AC power with nothing else running, one thread, one round.

**The shape** (bench only: `magpie-bench pieces ... stay`). There are no piece documents. A span keeps the text of its NEW pieces in `input` / `output`, stored and indexed with positions as today; pieces that are next to each other in the text are continuous in the positions, and between two runs of own pieces there is a gap of 4,096 positions. A piece that an earlier span of the same trace and hour holds is a pointer: the recipe names it, the span has an `r_piece` term for it, and the words of the pointer pieces that the span's own text lacks are in the words fields (W, F52). A word search reads the lists of the own text and of W. A phrase is the plain phrase query on the own text and, next to it, a search of the pointers: the places of the phrase or of its left or right part in the owners' text, with positions, then the spans that point there.

**Checks.** Every text of all 2,169,737 spans was read back from the index and compared with the raw text: 0 differ. All 3,970 search answers of the timed run, and all of the counted run, equal a scan of the raw texts: 0 wrong. Six new kinds of needle for the new phrase rules, 30 each. 27 planted bugs, all caught (three only by a unit test: the `dev` data has no text for them).

**Bytes** (store bytes / raw bytes, zstd 9 and 1 MB blocks; `results/pieces-1d-TABLES.md` section 1).

| Data set | Today | Step 1b | W (F52) | **Step 1d** | 1d minus today, points |
|---|---|---|---|---|---|
| `heavy` | 0.424 | 0.177 | 0.304 | **0.243** | -18.1 |
| `small` | 0.457 | 0.397 | 0.521 | **0.430** | -2.7 |
| `real-swe-smith` | 0.332 | 0.279 | 0.335 | **0.291** | -4.1 |
| `real-wildchat` | 0.618 | 0.608 | 0.721 | **0.604** | -1.4 |
| `real-lmcache-new` | 0.373 | 0.332 | 0.397 | **0.342** | -3.2 |
| `real-lmcache` | 0.268 | 0.028 | 0.051 | **0.041** | -22.8 |
| `real-swe-smith`, full history | 0.247 | 0.033 | 0.057 | **0.050** | -19.8 |

Smaller than today on all seven, and smaller than W on all seven. `heavy` at 0.243 is under the three rivals of our own older runs (OpenObserve 0.33, ClickHouse 0.39, Quickwit 0.413: MARKET.md section 5); that is a number of a throw-away index against older runs, not a claim. The new fields (piece tables, `r_piece`, recipes) are 0.22 to 1.06% of raw, W 1.27 to 6.59%.

**Times** (time with step 1d / time today; the list of the 50 newest spans, and the count in brackets; `results/pieces-time-1d-TABLES.md` has every kind and the traces).

| Kind of search | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | `real-lmcache-new` | `real-lmcache` | `real-swe-smith`, full history |
|---|---|---|---|---|---|---|---|
| word: common | 1.00 (1.14) | 1.00 (1.00) | 0.99 (0.98) | 0.99 (0.97) | 0.99 (1.07) | 1.00 (1.19) | 1.02 (1.15) |
| word: rare | 1.01 (1.57) | 1.00 (1.49) | 1.00 (1.58) | 1.00 (1.57) | 1.00 (1.78) | 1.01 (1.67) | 1.01 (1.53) |
| two words | 1.01 (1.05) | 1.00 (0.99) | 0.99 (1.01) | 0.98 (0.97) | 0.99 (1.01) | 1.13 (1.66) | 1.01 (1.02) |
| letters inside a word | 1.60 (1.60) | 1.90 (1.96) | 1.24 (1.25) | 1.36 (1.37) | 1.24 (1.23) | 1.41 (1.42) | 1.39 (1.39) |
| phrase: every match inside a piece or inline | 1.74 (2.03) | 2.66 (6.02) | 2.46 (2.90) | 2.08 (3.66) | 2.24 (3.05) | 0.71 (0.64) | 0.83 (0.81) |
| phrase: found only over a border in some span | 1.48 (1.64) | 2.28 (3.63) | 2.73 (3.30) | 1.93 (2.67) | 3.72 (5.70) | 0.78 (0.77) | 1.08 (1.08) |
| phrase: 10 positions or more | 1.50 (1.58) | 2.02 (2.32) | 2.06 (2.61) | 1.79 (2.22) | 5.93 (7.42) | 0.41 (0.40) | 0.61 (0.59) |
| phrase: not in the data | 2.86 (3.46) | 5.05 (6.73) | 3.73 (3.88) | 2.58 (3.01) | 3.84 (4.38) | 2.65 (2.66) | 0.95 (0.95) |
| new: over the border of two pointer pieces | 2.06 (2.89) | 3.11 (7.43) | 3.28 (7.58) | 1.90 (4.90) | 4.86 (18.2) | 2.41 (2.59) | 5.27 (5.69) |
| new: the end of one own run and the start of the next | 29.3 (34.0) | 6.14 (8.14) | 4.83 (6.55) | 3.15 (4.24) | 17.3 (20.0) | 1.21 (1.22) | 1.44 (1.46) |

In ms for one phrase that is in the data, the list: on the four data sets with few repeats today 0.07 to 1.7, with step 1d 0.19 to 4.3.

**What it says.**
- **Bytes: the aim is met and passed.** The aim was "within 1 point of today where text does not repeat". Step 1d is 1.4 to 4.1 points under today there, and 18 to 23 points under today where text repeats.
- **Words: the same as today** for a list (0.98 to 1.13). The count of a rare word is 1.5 to 1.8 times today's (it reads four lists in place of two; in ms both are under 0.02). The one word in most spans of `real-wildchat` again has a count of 0.75 ms against 0.002 ms (F52): not looked into.
- **Phrases are not fixed.** The expectation was "today's time where text does not repeat". Measured, for the list: 1.5 to 9.7 times today for the old kinds on the five data sets that are not history-heavy, and up to 29 times for one new kind on `heavy`. Where each call holds the whole history, the old kinds are 0.38 to 2.65 times today's time (a phrase that is in the data: 0.38 to 1.33) and the new kinds 0.66 to 5.27 times.
- The cause is in the search, not in the index: on these indexes every segment has some pointer, so the pointer search runs for every phrase, next to the plain query, and reads the same lists again. How the time splits between the two was not measured.
- **Reading one span back** needs other spans' documents: median 0 on five data sets and 2 on the two history-heavy ones; the 99th percentile is 1 to 19, and 65 and 90 on the history-heavy ones (`results/pieces-1d-TABLES.md` section 4). Not timed.

**Decision.** The index shape of step 1d is the one to build on: it wins the bytes on every data set and keeps the word search. Before the store changes, one more bench step (1e) must make the phrase search cheap where few spans have pointers: measure where the time goes, then one pass in place of two, and no pointer search where no span can match. The rule stays: no kind of search more than 3 times slower than today on real data.

**Limits.** As F51 and F52: the bench's indexes, not a store; warm runs; one thread; one round. The "today" of each ratio is the control index of the same run. Two reader caches of the timed run (which pieces someone points to; which spans the pointer search reads) are built once and not counted: a store must keep them up to date at each commit, so the times lean in favour of step 1d. `contains` with several pieces and `prefix` are not in the bench. A phrase of 4,096 positions or more is not exact in this shape. In the real store a span that others point to can be replaced by `upsert`: the design for that is not built (the helper's note proposes that the new version keeps the piece numbers, with a holder document as the rare fallback).

## F55. What masking costs: with 10 rules a load takes 0 to 10% longer, after one check of all rules in one pass (before: 10 to 72%)

**Status: MEASURED** (`results/anu46-timed/before/` and `after/`, each `r1`, `r2` with `plain/` and `mask/`; scripts and order of the runs: `results/pieces-time-1d-and-mask-run.sh` and `-run.log` for "before", `results/anu46-timed/after-run.sh` and `after-run.log` for "after"). Date: 2026-12-01. Ticket ANU-46. One machine, AC power, nothing else running, two rounds, each load with the policy right after the same load without it. Every answer checked: 0 wrong.

**What was run.** `bench/magpie/run.sh <data> zstd9-b1048576` with and without `MASK=bench/magpie/mask-10-rules.json` (the five built-in rules and five regexes), on four data sets, and the live scenario on `small`. The policy matches nothing in `small` and `heavy` (made-up words). It masks 27,620 values in `real-swe-smith` and 9,112 in `real-wildchat`; the 8 checks of those data sets still pass.

**Before** (F53 as built: each rule makes its own pass over each text). Load time, round 1 / round 2:

| Data set | No policy, s | 10 rules, s | More time | Per MB of raw data |
|---|---|---|---|---|
| `small` | 15.31 / 15.46 | 18.04 / 18.25 | 18% / 18% | 2.4 ms |
| `heavy` | 44.95 / 44.53 | 76.38 / 76.65 | 70% / 72% | 6.6 to 6.8 ms |
| `real-swe-smith` | 10.70 / 10.76 | 16.04 / 16.01 | 50% / 49% | 4.4 ms |
| `real-wildchat` | 13.08 / 13.16 | 14.41 / 14.45 | 10% / 10% | 1.4 to 1.5 ms |
| `small`, live (upserts per s) | 18,370 / 18,518 | 16,702 / 15,904 | 9% / 14% fewer | |

**The change.** `Mask` compiles all rules into one set (`regex::RegexSet`). One pass over a text says which rules have a match in it at all; only those rules then run. Most texts have no match, so most texts get one pass in place of ten. The answers do not change: the same rule code finds and checks the matches. The masked counts are the same before and after (27,620 and 9,112).

**After.**

| Data set | No policy, s | 10 rules, s | More time |
|---|---|---|---|
| `small` | 15.20 / 15.52 | 15.18 / 15.42 | -0.1% / -0.7% |
| `heavy` | 43.54 / 44.52 | 47.95 / 47.75 | 10.1% / 7.3% |
| `real-swe-smith` | 10.80 / 10.71 | 10.67 / 10.77 | -1.2% / 0.6% |
| `real-wildchat` | 13.28 / 13.22 | 13.22 / 13.17 | -0.4% / -0.4% |
| `small`, live (upserts per s) | 18,994 / 18,277 | 18,776 / 19,019 | 1.1% fewer / 4.1% more |

**How to read it.**
- A load of the benchmark has two threads at work: the caller (JSON parse, masking, the write log) and the writer thread (the index). On three data sets the writer thread is the slower one, so the masking work of the caller does not show in the load time any more. It is still CPU time: `magpie-server mask-test` with the 10 rules on the first 200 MB of the `heavy` file, as one text, takes 0.57 s (three runs), and 0.11 s with one rule that never matches. So about 2.3 ms of one core per MB for these 10 rules (that text has one match, so one rule ran over it a second time).
- On `heavy` (spans of 25 KB of text) the caller is the slower thread with the policy: 7 to 10% more load time.
- A caller that is already the slow side (many small writes from one thread, a server at its limit) pays the CPU time in full. Not measured: the server under load with a policy.

**Limits.** Two rounds, one machine. Ten rules of this policy; another policy costs another time (a pattern that matches in most texts runs its own pass on them). The cost of the replace step is in the two real data sets only (27,620 values masked in 341,370 spans, 9,112 in 454,445); a policy that masks most texts was not timed. Query times are not changed by masking (the policy is not used by a read) and are not compared here.

## F56. Pieces, build step 1: the file format of schema 10 is in the store, with nothing in it. No answer changes, and the store has the same size

**Status: BUILT and TESTED. Bytes MEASURED. Times MEASURED after the merge (the last paragraph of this section; the text above it is from before that run).** Date: 2026-12-01. Ticket ANU-72. Base: `main` at `189a126`. Design: `docs/DESIGN-PIECES.md` sections 2 and 10 (step 1). Decisions D80, D81, D82. One machine.

**What it is.** The first build step of "keep a repeated piece of text once" in the real store. It changes the file format once, before any code cuts a text. No text is cut. A store of this build holds the texts, the words and the positions that a store of `main` holds, plus one mark in the index for a text that ends with a word too long to index.

**What was built.**

| Part | Where | What it does now |
|---|---|---|
| Schema 10 | `span.rs` `schema`, `SCHEMA_VERSION` | 11 new fields on span documents, the last 11 of the schema: `p_in`, `p_out`, `o_in`, `o_out`, `r_in`, `r_out` (columns), `r_in_end`, `r_out_end` (stored), `r_piece` (terms, no fieldnorms), `w_in`, `w_out` (words, no positions, tokenizer `whitespace`). All empty |
| The analyzer of the text fields | `tokenizer.rs` `field_analyzer`, registered as `magpie` | The words of the plain analyzer at the same positions, each 0 positions long; an end mark (U+0002) at the position of a last word that is too long to index; a gap mark (U+0003, 4,096 positions) for an empty value. So the values of one text follow each other with no hole |
| A text that is empty | `Fields::to_doc` | No value (before: an empty value). `has_input` and `has_output` are as before |
| Query words | `tokenize` in `query.rs` | From the plain analyzer, never from the analyzer of the field |
| The phrase limit | `Store::build`, `MAX_PHRASE_POSITIONS` | A phrase of 4,096 positions or more is refused (`InvalidQuery`; HTTP 400). New limit of the API |
| The counter of piece numbers | `CommitInfo::next_piece`, `Writer::next_piece` | In the payload of every commit of both indexes; read from the span index at `open`. It is 0 in every store (nothing is cut) |
| The read of a text | `span::stored_text` | All values of `input` or `output` of a document, one after the other. Today: one value or none |
| `Options::pieces` | Rust, Node (`pieces`), Python (`pieces`) | Default off. It changes nothing; its doc text says "not built yet" |
| Old stores | `payload_seq` | A store of schema 9 is refused at `open`: "format magpie schema 9, this build reads magpie schema 10". The way up: `export` with the old build, `magpie-server import` with this one |

**Why no answer changes.** For a text field with one value, the index of the new analyzer holds the same (word, document, positions) entries as the index of the plain analyzer, and one thing more: the end mark. The test `one_value_has_the_positions_of_the_plain_analyzer` (`tokenizer.rs`) compares the two for 3,019 texts in one Tantivy index: words, words of 255, 256, 300 and 1,000 bytes at the start, in the middle and at the end, JSON escapes, Han, kana, Thai, Korean, Khmer, Hindi, signs only, and the empty text. So the reference copies of the word rules (`tests/model.rs`, `bench/real/convert.mjs`) are not changed. A query cannot name a mark: its words come from the plain analyzer.

**Tests.** All run on the final code of this step, on this machine. Each result was read, not only the exit code.

| Suite | Command | Result |
|---|---|---|
| Core: unit, smoke, model, the others | `cargo test --release -p magpiedb -- --test-threads=4` | 158 passed, 0 failed, 10 ignored (the ignored ones are tools that need a store or a file). The model test: 18 of 18 |
| Server | `cargo test --release -p magpie-server` | 54 passed, 0 failed (the 8 S3 tests print SKIPPED in this run: no MinIO) |
| Server on S3 (MinIO) | `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` | 8 passed, 0 failed |
| Node package | `(cd bindings/node && npm ci && npm run build && npm test)` | 270 passed, 0 failed |
| Python package | the command of `AGENTS.md` | 24 tests, OK |
| The shared examples (`testdata/query-examples.json`, 248 with 3 new ones for the limit) | in the three suites above | passed in the server, Node and Python |
| The 8 checks through Node and Python | `node bench/node/run.mjs dev`, `python bench/python/run.py dev` | every line `ok=true` (9 each), 0 `ok=false` |
| Benchmark answers, `dev` | `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks right (Q1 to Q8, Q12 to Q23) |
| Benchmark answers, `dev`, live | `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 checks right |
| Benchmark answers, `small` | `bench/magpie/run.sh small zstd9-b1048576`, two loads | 22 of 22 right in both |
| Crash test, disk | `magpie-stress crash --durability disk --n 20` | pass: 20 kills (8 between the two commits), 0 of 416 acknowledged writes lost. `results/stress-crash-anu72-step1-disk.json` |
| Crash test, os | `magpie-stress crash --durability os --n 20` | pass: 20 kills (5 between the two commits), 0 of 487 acknowledged writes lost. `results/stress-crash-anu72-step1-os.json` |
| Import proof | `bench/import/run.sh dev 256` | 8 of 8 checks right, the export of the imported store equal to the export of the direct load (same sha256), 0 lines refused |
| No warning | `cargo check --workspace --all-targets` | 0 warnings, 0 errors |

The result files of the benchmark runs and of the import proof were written outside `results/` (`RESULTS=<a /tmp folder>`): their times are from a busy machine and are not results.

**New tests.**
- `crates/core/src/tokenizer.rs`: `field_analyzer_words` (the words, the lengths and the marks, for the 3,019 texts), `one_value_has_the_positions_of_the_plain_analyzer` (above), `values_follow_each_other` (several values, long words at the end of a value, empty values, a value with no word: the positions by hand).
- `crates/core/src/span.rs`: `a_text_is_all_its_values`, `the_fields_of_pieces` (the 11 fields and their options).
- `crates/core/tests/pieces.rs`: `an_empty_text_has_no_value` (reads back as before; no value and no mark in the files), `a_query_that_ends_with_a_long_word` (finds what it found before; the end marks of the store are where they must be), `a_phrase_has_a_limit` (4,095 positions pass and find the text, 4,096 are refused: words, long words between two words, Han characters, `contains`, `prefix`, `errorText`, in a filter tree, in a trace query), `next_piece_survives_a_reopen`, `next_piece_survives_a_crash` (a kill before a commit, between the two commits, and between the two commits of a drop), `the_option_changes_nothing_yet`.
- `crates/core/tests/scores.rs`: the schema that is refused is now 9.

**Planted bugs.** 18 bugs, planted one at a time by a script (`results/anu72-step1/plant.py`); the result is `results/planted-bugs-anu72-step1.jsonl`. 17 failed a test. Among them: bug 13 of the design (a query tokenized with the analyzer of the field), bug 18 of the design (`next_piece` starts at 0 after a reopen), the phrase limit off, an empty text given an empty value.
- **1 is not caught: "a list preview takes only the first value of a text".** No store holds a text of several values until build step 2 cuts one, so the wrong code gives the right preview today. The step that cuts must catch it.
- The first run of the script found a gap in the tests: "the commit that ends a half-done drop writes `next_piece` as 0" passed. With a write log, `open` makes one more commit after that one, with the right number. The crash test of the drop now runs with no write log, and the bug fails it.

**Bytes.** `bench/magpie/run.sh small zstd9-b1048576` (809,982 spans, 1,132,541,551 raw bytes; the load, then the extra load), two loads with this build and two with `main` at `189a126`, then `disk::parts` on each store. Source: `results/anu72-step1/parts-small-*.json`, summed in `results/anu72-step1/bytes-small.json` (made by `bytes.py` in that folder).

| | This build (schema 10) | `main` (schema 9) |
|---|---|---|
| Store, load 1 | 604,990,305 | 604,989,697 |
| Store, load 2 | 605,001,270 | 604,993,935 |
| Share of raw | 0.5342 | 0.5342 |
| Word lists, span lists and positions of `input`, `output`, `error` | 299,420,036 | 299,420,036 (equal for each of the 9 numbers) |
| Stored spans (doc store of the span index) | 183,760,197 | 183,760,197 |
| The 11 new fields, span index (5 segments) | 675 | not there |
| The 11 new fields, traces index (5 segments) | 888 | not there |
| `meta.json`, each of the two | 27,707 and 27,704 | 25,605 and 25,602 |

- The 11 empty fields cost **1,563 bytes** in this store: 75 bytes for each of 9 fields in the span index, 73 or 150 in the traces index (5 segments each; the two fields that are only stored have no bytes of their own). And 2,102 bytes more in each `meta.json` (the schema is in it; the design said about 2.6 KB).
- The mean of the two loads is 3,972 bytes above `main`: **0.0004 points** of the raw bytes. Two loads of ONE build differ by 4,238 bytes (`main`) and 10,965 bytes (this build): the doc store of the traces index is not the same from load to load. So the difference between the builds is inside the noise. The stop rule of step 1 is "at most 0.1 point larger".
- The nine numbers of the text fields are equal in the two builds, so no text of `small` ends with a word of 256 bytes or more: the end mark costs nothing here. Its cost on real data is **not measured**: one entry in the span list of one word, for each text that ends with such a word.

**Times: not measured.** The stop rule of step 1 (no load and no query more than 5% slower than `main`) is open. The run, on a quiet machine on AC power, `main` and this branch back to back, in one session:
`RESULTS=<absolute dir> bench/magpie/run.sh small zstd9-b1048576` and `... heavy zstd9-b1048576`; compare `ingest_seconds`, `extra.extra_seconds` and each `queries.*` in the two result files. The loads of this section ran on a busy machine (57 to 70 s for a load that takes 15 s on a quiet one, F55): no time of them is a result.

**What did not hold in the design.**
1. `internals::schema()` cannot have the 11 fields: the bench (`bench/magpie/src/pieces/index.rs`) adds fields with the same names, and Tantivy panics on a name twice. It still gives the schema without them; `internals::store_schema()` is the whole one. For the same reason `Fields` has no handle for the new fields yet (`internals::SpanDocs` runs on the bench's schema, which has no `p_in`). Step 2 must first move the bench to the core's schema.
2. The design names the model test for planted bug 18. The model has no pieces yet: a test of its own catches it, with a test switch that uses up piece numbers (`testing::PIECES_PER_SPAN`).
3. `error` has the analyzer of `input` and `output`, so it gets the end mark too. It never has an empty value (an empty error is "not set").
4. A value with no word in it still moves the next value one position on. Read in Tantivy 0.27 (`index_text`) and tested (`values_follow_each_other`). The cut rule of the design never makes such a piece; a later step must keep it so.

**Limits.** One machine. No time measured. Bytes on one data set of made-up text, two loads each. The 11 fields are empty: what they cost with values in them is a question for build step 2 (`disk::parts`). The bench of ANU-72 (`bench/magpie/src/pieces*`) was not changed and still compiles; its "today" index now gets no value for an empty text, like the store. It was not run again.


**A second review** (2026-12-01, another model, read-only, with scratch tests of its own; it ran 141 of the repo's tests). No defect found in the code of this step. It checked: the old and the new tokenizer on long words, scripts without spaces, combining marks, empty and sign-only texts and literal control marks; every place that makes query terms (4,095 positions accepted, 4,096 refused); the end mark in `error` (indexed, and no query term can reach it); the counter across commits, reopen and repair; the schema checks; the options of the 11 fields against Tantivy's source; every reader of a text of several values (no reader of `input` or `output` in the core takes the first value only). Three gaps in the tests, with what was done:
- the schema check was tested with both indexes changed at once: now each index alone (`each_index_alone_refuses_another_schema`);
- no test for a payload with no counter or a counter that is not a count: now `next_piece_missing_or_wrong_in_a_payload` (null, a negative number, a string and a fraction refuse the open);
- no test with a STORED span of several values (exports, previews, summaries after a reopen): not added here, because no writer makes such a span before step 2. It is the first test of step 2.
Not checked by the review: the server over HTTP, the Node and Python suites, S3 on MinIO, the stress runs (all of these are in the 18 suites run on this step: core 158 passed, server 54, Node 270, Python 24, S3 8, crash test 20 kills each mode with 0 lost).

**Times, measured after the merge** (2026-12-01; `results/anu72-step1-timed/`: the result files of each round, `run.sh`, `run3.sh`, `run.log`). The code before this step (`010ccec`) and `main` at `b06d577`, back to back in one session, `bench/magpie/run.sh <profile> zstd9-b1048576`, one machine, AC power, no build running (the log has the load of the machine at each start). Two rounds of `heavy`, `small`, `real-swe-smith`, `real-wildchat` and `small live`, then three more rounds of `heavy`. Every answer was right in every run (22 checks for `heavy` and `small`, 8 for the others, the live checks). A query time is the median of 7 warm runs; a ratio is new / old.

| Data | Rounds | Load, new / old, each round | Store, new minus old | Queries | Query ratio, from the medians over the rounds | Above 1.05 in every round |
|---|---|---|---|---|---|---|
| `heavy` | 5 | 1.002, 1.004, 1.015, 1.040, 1.028 (extra load: 1.033, 1.009, 1.040, 1.036, 1.006) | +6,307 to +7,541 bytes of 1.99 GB | 22 | 0.879 to 1.053 | none |
| `small` | 2 | 0.997, 0.962 (extra load: 1.018, 1.001) | +5,159 and +10,786 bytes | 22 | 0.811 to 1.029 | none |
| `real-swe-smith` | 2 | 0.995, 1.007 | +6,187 and +6,486 bytes | 8 | 0.815 to 1.003 | none |
| `real-wildchat` | 2 | 1.027, 1.034 | -7,591 and +14,674 bytes | 8 | 0.907 to 1.059 | none |
| `small live` | 2 | 1.034, 1.019 (upserts each second: 19,042 and 18,323 before, 18,424 and 17,984 now) | -7.6 MB and +2.4 MB of 0.67 GB | 8 | 0.948 to 1.116 | none |

What this says about the stop rule (no load and no query more than 5% slower):

- **Loads: inside the rule.** 0 to 4% slower, one load 4% faster. The live writes are 2 to 3% lower in this run; an earlier reading of "2 to 12% lower" was from runs that were not back to back.
- **Store size: equal.** A few KB more (the 11 fields in the two `meta.json` files); a live store differs more from one run to the next than from one build to the other.
- **Queries: no query is more than 5% slower in every round. One is over the line by its median: Q8 on `heavy`** (a word AND a kind AND a time range, count 160). Its five ratios are 1.087, 1.040, 1.039, 1.145, 1.068: 0.1335 ms before, 0.1406 ms now, 7 microseconds. By the best of the 7 runs of each round it is 1 to 3% slower (0.1287 to 0.1310 ms before, 0.1304 to 0.1333 ms now). Q21b on `heavy` (sums by hour and model with an exact p95) is 2 to 10% slower in its five rounds (median 1.038; 0.83 ms before, 0.87 ms now).
- **The cause of these two is not found.** What is known: the same two queries are not slower on `small` (Q8: 1.013 and 0.959; Q21b: 0.983 and 0.975), and Q8 is 14% faster on `real-swe-smith`. The code on their path did not change in this step, but for the words of the query, which now come from the plain analyzer (Q1, a word count, is 12 to 19% faster on three data sets, 1 microsecond). The index bytes of the words are the same (the table of bytes above). So a cause in the format is not likely, and a cause in how the compiler laid out the new binary is possible: **that is a guess, not a measurement.**
- **Decision:** step 2 starts. The two queries stay on a list: the timed run of step 2 reads Q8 and Q21b on `heavy` first, against `010ccec` too. If they are then more than 5% slower in every round, the cause is found before step 3.
- `small live`: the cells above 1.05 are in one round each and go the other way in the other round (Q4: 1.322 and 0.959; Q6: 1.186 and 0.798; Q1: 0.789 and 1.135). A live store has other segments in each run. Two rounds do not settle them.

**Limits of the times.** One machine, one session, 2 rounds for four of the five runs. Times under 0.01 ms (Q1) move by 10 to 20% from run to run.

## F57. Pieces, step 1e: with a "stitch" at each seam a phrase search takes 0.1 to 1.4 times today's time (before: up to 26 times). Cost: 0.4 to 3.2% of the raw bytes, and `small` is then 0.5 points larger than today

**Status: MEASURED in the bench** (throw-away indexes, not a store). **Not built in the store.** Date: 2026-12-01. Ticket ANU-72, bench step 1e (step 0 of the build order in `docs/DESIGN-PIECES.md`). Code at `08a33a6`, on the core of schema 10. One machine, AC power, nothing else running, one thread.
Files: bytes, checks, counted work: `results/pieces-1e-*.json`, table `results/pieces-1e-TABLES.md`; the split of the time before the change (clocks inside the search on a busy machine, NOT timed results): `results/pieces-1e-split-*.json`; planted bugs: `results/pieces-planted-bugs-step1e.jsonl`; times: `results/pieces-time-1e-*.json`, table `results/pieces-time-1e-TABLES.md`, order of the runs `results/pieces-time-1e-run.log`.

**Where the time of step 1d went** (F54: a phrase 1.5 to 9.7 times slower where text does not repeat). The split says: the plain phrase query on the index of step 1d takes 0.06 to 0.88 of today's time, so the index shape costs nothing; the whole loss is the search of the pointers, which ran for every phrase. Its parts: the list of the rarest word with positions (21 to 76% of it), the parts at the borders of pieces (12 to 52%), the step from pieces to spans (7 to 35%).

**What changed.**
- **The index: stitches.** A seam is a place where two pieces follow each other in a text but are not neighbours in the own text of one span. For each seam the span keeps the words of the 8 positions before it and the 8 after it, with positions, not stored (fields `x_in`, `x_out`).
- **The search** (`bench/magpie/src/pieces/one.rs`). A phrase of 9 positions or fewer: one pass, a plain match on the own text and on the stitches, then the lists of the pieces that a match lies in. A phrase of 10 positions or more: these answers first, then a test of only the spans that have all its words and are not answers yet. A word search did not change.

**Bytes: store / raw, zstd 9 and 1 MB blocks** (`results/pieces-1e-TABLES.md`, section 1).

| Data set | Today | Step 1d | Step 1e | Stitches, % of raw |
|---|---|---|---|---|
| `heavy` | 0.423 | 0.242 | 0.253 | 1.02 |
| `small` | 0.440 | 0.413 | **0.445** | 3.24 |
| `real-swe-smith` | 0.330 | 0.289 | 0.295 | 0.59 |
| `real-wildchat` | 0.591 | 0.577 | 0.581 | 0.44 |
| `real-lmcache-new` | 0.371 | 0.340 | 0.345 | 0.52 |
| `real-lmcache` | 0.268 | 0.041 | 0.051 | 1.03 |
| `real-swe-smith-full-history` | 0.247 | 0.050 | 0.066 | 1.61 |

**`small` is now 0.5 points LARGER than today.** "Smaller than today on all seven data sets" (D78) does not hold with stitches of 8 positions. On the six other data sets the index is 1.0 to 21.7 points smaller than today.

**Checks.** Every text read back equal. 0 wrong answers on all seven data sets for both searches (627 to 690 needles each, each answer against a scan of the raw texts). In the timed run: 0 runs with a wrong answer. 31 planted bugs caught, and 3 variants that must pass, pass. Two of the bugs are caught by few needles (1, 1 and 8; 6 and 4): the generator makes their shape rarely.

**Times: time with pieces / time today**, each a ratio of sums of medians of 7 warm runs. `1d` is the search of step 1d on the same index in the same session.

| Data set | Phrase kinds, the 50 newest spans: 1d | 1e | Phrase kinds, the count: 1d | 1e | Words, the list: 1e | Letters inside a word: 1e |
|---|---|---|---|---|---|---|
| `heavy` | 1.48 to 14.03 | 0.36 to 1.25 | 1.56 to 17.56 | 0.19 to 1.29 | 1.00 to 1.03 | 1.56 |
| `small` | 2.07 to 11.90 | 0.54 to 1.44 | 2.40 to 13.23 | 0.46 to 1.56 | 1.00 to 1.15 | 1.90 |
| `real-swe-smith` | 1.95 to 6.27 | 0.75 to 1.13 | 2.34 to 10.09 | 0.53 to 1.18 | 0.99 to 1.03 | 1.24 |
| `real-wildchat` | 1.59 to 3.66 | 0.82 to 1.11 | 1.99 to 8.99 | 0.65 to 1.18 | 0.98 to 1.12 | 1.36 |
| `real-lmcache-new` | 1.86 to 26.39 | 0.95 to 1.26 | 2.78 to 33.17 | 0.81 to 1.40 | 0.99 to 1.17 | 1.23 |
| `real-lmcache` | 0.38 to 2.70 | 0.10 to 1.32 | 0.37 to 2.95 | 0.07 to 1.49 | 1.00 to 1.13 | 1.42 |
| `real-swe-smith-full-history` | 0.62 to 4.12 | 0.17 to 1.02 | 0.59 to 4.54 | 0.10 to 1.01 | 1.00 to 1.03 | 1.38 |

- **The rule of the design holds** (no kind of search more than 3 times slower than today on real data): the worst phrase kind is 1.49 (a count on `real-lmcache`).
- The targets of this step (a phrase kind of the earlier steps at most 1.3 times today, a new kind at most 2 times): met but for one cell, a phrase of 10 positions or more on `small`, 1.40.
- The kind that is slowest in most columns: a phrase over a whole own piece with a pointer piece on one side (1.02 to 1.44 in the list). Long phrases on `heavy` and `small`: 1.21 and 1.40.
- Where each call holds the whole history (`real-lmcache`, full history), the phrase kinds of the earlier steps take 0.10 to 0.86 of today's time.

**Not fixed by this step, as in F54.**
- "Letters inside a word" (`contains`): 1.23 to 1.90 times today. It walks the word lists of four fields in place of two.
- The count of one word. A rare word: 1.3 to 1.9 times today, times of microseconds. A word in most spans on `real-wildchat` (one needle): 0.002 ms today, 0.762 ms with pieces, 381 times. The cause is not looked into; a guess is that today's count of this word is answered without a walk of its list. **OPEN before build step 3.**
- `contains` with several pieces and `prefix`: not in the bench.

**What did not work** (both measured with rough clocks only).
- The search with no stitches: every span with all the words of the phrase is a candidate. 2.2 to 3.6 times today on five data sets.
- Stitches of 4 positions: `small` is 0.430 (under today), but phrases of 6 to 9 words on `real-lmcache-new` were 5 to 8 times today. Measured on those two data sets only; no result file was kept: **to measure again before it is used as an argument.**

**What the reader keeps** (per segment): one bit for each piece number that a span points to (15 to 131 KB for a data set), one bit for each span that brings such a piece (6 to 101 KB), 29 bytes more. A commit must set the bits of a new segment from its `r_piece` list: a missing bit loses answers. The long-phrase search needs piece numbers that grow with the document number inside a segment (true in the 36 segments here). **This upkeep is described, not built and not tested.**

**Limits.** One machine. Throw-away indexes with 1 to 19 segments, no deletes, no `upsert`, no merge that changes the order of documents. The bench's needles. No store, no commit every 500 ms.

**Decision: D83.**

## F58. Pieces, build step 2: the store can cut a long text into pieces, behind a test switch. Every text reads back and every answer is today's. With no pointer the store is 0.87 points larger

**Status: BUILT and TESTED. Bytes MEASURED. Times NOT measured** (the commands are at the end). Date: 2026-12-01. Ticket ANU-72. Base: `main` at `7e3904b`. Design: `docs/DESIGN-PIECES.md` section 10 (step 2). Decisions D84 to D88. One machine.

**What it is.** The second build step of "keep a repeated piece of text once". The real store cuts a text of 256 bytes or more into pieces of about 1 KB. Every piece stays in its own span: there is no pointer, so no store gets smaller. The step is there to prove two things in the real store before the pointers come: the index of a text that is kept as many values holds the words and positions of the whole text, and every read gives the text back byte for byte. The cut is behind a test switch. A store of the product cuts nothing, and `Options::pieces` still does nothing.

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The cut rules, one copy | `crates/core/src/cut.rs` (`Cutter`, `Places`, `words_end`, `runs`) | Rule 1 (the end bytes with no word, at most 256, are kept apart), rule 3 (a gear hash; a cut from 256 bytes on where its top 10 bits are zero; forced at 8,192 bytes), rule 4 (the cut moves to a safe place where the piece has 8 positions). The words come from the store's tokenizer. The bench takes all of this from `magpiedb::internals`; it keeps rule 2 (a known end piece), the table of a trace, R and the seams |
| The switch | `testing::CUT_TEXTS` | Per thread, taken at `open`. Its start value is the environment variable `MAGPIE_TESTING_CUT_TEXTS=1`, read in that one place. `testing::PIECES_PER_SPAN` is gone |
| The write, caller's thread | `prepare_spans`, `Fields::to_doc` | With the switch on, a text of 256 bytes or more: one value of `input` / `output` for each piece; `o_in` / `o_out` (for each piece `end position << 1`, the gap bit 0); the end bytes in `r_in_end` / `r_out_end` |
| The write, writer thread | `Writer::apply`, `Fields::number_pieces` | The piece numbers from the counter of the store (`next_piece`, D81): `p_in` / `p_out` (own numbers) and `r_in` / `r_out` (the recipe), the same runs, the input first. A run is `first << 8 \| (count - 1)`, at most 256 numbers |
| The reads | `Fields::text`, `Fields::text_start` | A text is all values of its field, then the end bytes. A preview copies only the values that hold its characters. `get_span`, `get_trace`, `export`, the previews of `search_query`, and `stored_texts` (the previews that a list or the writer reads from a stored span) go through these two |
| The bench's schema | `bench/magpie/src/pieces/index.rs` | The store's schema (`internals::store_schema`) with the bench's own fields after it. `internals::schema()` is gone. So `Fields` has handles for the fields of pieces (F56, note 1) |
| Runs with the switch | `CUT=1 bench/magpie/run.sh`, `magpie-stress crash --cut` | The store and the result file get `-cut` in their names; the result says `"cut_texts": true` |
| `disk::parts` | `crates/core/src/disk.rs` | Also: how many values each stored field has, and how many texts are cut into how many pieces |

**Why no answer changes.** The analyzer of the text fields (F56) puts the words of a value right after the last word of the value before it. Rule 4 of the cut never cuts inside a word, inside a character or right after a backslash, and a piece that is not the last has 8 positions or more, so it is never a value with no word. So the words of the pieces, one after the other, are the words of the text at the same positions. Measured on `small`: the word lists, the span lists and the positions of `input`, `output` and `error` have the same number of bytes with the switch on and off, for each of the 9 numbers (299,420,036 bytes together). One thing is new in the index: a PIECE that ends with a word too long to index has the end mark at the position of that word (the whole text has the mark only at its own end). No query can name the mark.

**Tests, the switch OFF** (every store of the product). All on the final code of this step, on this machine. Each result was read, not only the exit code.

| Suite | Command | Result |
|---|---|---|
| Core: unit, smoke, model, the others | `cargo test --release -p magpiedb -- --test-threads=4` | 171 passed, 0 failed, 10 ignored (the ignored ones are tools that need a store or a file). The model test: 19 of 19 (18 as before, and `model_cut`). `tests/pieces.rs`: 13 of 13 |
| Server | `cargo test --release -p magpie-server` | 54 passed, 0 failed (the 8 S3 tests print SKIPPED: no MinIO on this machine. S3 on MinIO was NOT run for this step) |
| Node package | `(cd bindings/node && npm ci && npm run build && npm test)` | 270 passed, 0 failed |
| Python package | the command of `AGENTS.md` | 24 tests, OK |
| The 8 checks through Node and Python | `node bench/node/run.mjs dev`, `python bench/python/run.py dev` | 9 lines `ok=true` each, 0 `ok=false` |
| Benchmark answers, `dev` | `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks right (Q1 to Q8, Q12 to Q23) |
| Benchmark answers, `dev`, live | `bench/magpie/run.sh dev zstd9-b1048576 live` | 8 of 8 queries and 4 of 4 live checks right |
| Benchmark answers, `small` | `bench/magpie/run.sh small zstd9-b1048576` | 22 of 22 right |
| Import proof | `bench/import/run.sh dev 256` | 8 of 8 checks right, the export of the imported store equal to the export of the direct load (same sha256), 0 lines refused |
| The bench of ANU-72 | `cargo test --release -p magpie-bench`; `DATA=$PWD/data bench/magpie/pieces1e.sh dev` | 9 passed, 0 failed; exit 0. Against the same run with the binary of `7e3904b` on the same data folder: every count and every checked answer of the result file is equal; 23 numbers differ, all of them bytes, by 416 of 2,714,535 (the larger schema in `meta.json` and the two empty columns) |
| No warning | `cargo check --workspace --all-targets` | 0 warnings, 0 errors |

**Tests, the switch ON.**

| Suite | Command | Result |
|---|---|---|
| The first test of this step | `a_cut_text_reads_back_everywhere` in `crates/core/tests/pieces.rs` | pass. Below |
| The model test with long texts | `cargo test --release -p magpiedb --test model model_cut -- --nocapture` | pass. Below |
| Core, the whole suite with the switch on | `MAGPIE_TESTING_CUT_TEXTS=1 cargo test --release -p magpiedb -- --test-threads=4` | 171 passed, 0 failed, 10 ignored. Every store of every test then cuts its texts of 256 bytes or more: the privacy test (`tests/delete.rs`: no byte of a secret in any file after a purge), the mask test, the previews, the exports, the 19 model tests |
| Server, Node, Python, the 8 checks through Node and Python | the commands above with `MAGPIE_TESTING_CUT_TEXTS=1` | 54 passed (S3: SKIPPED); 270 passed; 24 OK; 9 lines `ok=true` each |
| Benchmark answers, `dev` | `CUT=1 bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 right |
| Benchmark answers, `dev`, live | `CUT=1 bench/magpie/run.sh dev zstd9-b1048576 live` | 8 of 8 queries and 4 of 4 live checks right |
| Benchmark answers, `small` | `CUT=1 bench/magpie/run.sh small zstd9-b1048576` | 22 of 22 right (914,622 texts cut into 1,354,354 pieces) |
| Import proof | `MAGPIE_TESTING_CUT_TEXTS=1 bench/import/run.sh dev 256` | 8 of 8 right, the two exports equal, 0 lines refused. The sha256 of the export is the one of the run with the switch off: a store that cuts exports the same bytes. (The stores of a second run with `KEEP=1` were read: `next_piece` 3,654 after the direct load, 7,308 after the second import of the same file) |
| Crash test, disk | `magpie-stress crash --cut --durability disk --n 20 --tag anu72-step2-disk` | pass: 20 kills (4 between the two commits), 0 of 137 acknowledged writes lost; 961 texts cut into 3,277 pieces. `results/stress-crash-anu72-step2-disk.json` |
| Crash test, os | `... --durability os --n 20 --tag anu72-step2-os` | pass: 20 kills (4 between the two commits), 0 of 139 lost; 961 texts, 3,277 pieces. `results/stress-crash-anu72-step2-os.json` |
| Crash test, every trace a big one | `... --cut --big-from 2 --durability disk --n 20 --tag anu72-step2-big-disk` | pass: 20 kills (7 between the two commits), 0 of 284 lost; 1,960 texts, 7,101 pieces. `results/stress-crash-anu72-step2-big-disk.json` |

The crash test checks every span of a sample of traces and every summary after each kill (`Model::verify`), so a text that reads back wrong fails it. The result files of the benchmark runs and of the import proof were written outside `results/`: their times are from a busy machine and are not results.

**The first test: a stored span of several values, through every read** (`a_cut_text_reads_back_everywhere`). This is the gap that the second review of step 1 left open. Two stores get the same writes: one cuts, one does not. After each stage, 52 to 57 read calls must give the same answer in both, to the byte: the export, `get_trace` and `trace_spans` of each trace, `get_span` of each span, `search_query` and `find_traces` with previews of 0, 1, 149, 150, 151, 199, 200, 201, 300, 1,500 and 1,000,000 characters, `find_sessions` and `get_session`. The stages: the first commit; a reopen; then an `upsert` of a span whose trace the writer does not remember (the commit reads the previews of the root from its stored span: counted), an `upsert` of a span with cut texts, two copies of one span id by `write`, a `delete_trace`; then a drop by time that takes the root of a trace (its previews then come from a child with cut texts) and a `delete_traces` with a purge; then a close, a writer with the switch off, and a read-only store. The texts: 14 pieces with end bytes; Han text whose first piece is under 150 characters, so that the 200 characters of a summary's preview are in two values; one piece with end bytes; 600 bytes with no word; a last word too long to index; short and empty texts. The files of the store that cuts hold texts of several values and end bytes (asserted); the files of the other hold none.

**The other new tests.**
- `crates/core/src/cut.rs`: `the_pieces_have_the_words_of_the_text` (C1 and C2 of the design on about 600 mixed texts, for pieces of 64, 256 and 1,024 bytes: the pieces and the end bytes are the text; the words of the pieces, each tokenized alone, are the words of the text at the same positions; a middle piece has 8 positions and a quarter of the target size; the end position of each piece), `end_bytes_and_texts_with_no_word`, `the_cut_follows_the_content`, `the_cut_is_forced_at_eight_times_the_target`, `runs_of_numbers`.
- `crates/core/src/span.rs`: `a_text_is_all_its_values` (now with end bytes and with previews of every length), `a_long_text_is_cut_into_values`.
- `crates/core/tests/pieces.rs`: `the_index_of_a_cut_text_is_the_index_of_the_whole_text` (122 spans in both stores, 5 commits: the (field, word, span, position) entries of the two span indexes are equal, more than 200,000 of them, but for the end marks of pieces, and each of those is at a word too long to index; and more than 400 phrases over a cut, each as `phrase`, `contains` and `prefix`, count the same in both stores), `the_columns_say_what_the_document_has` (for each span of a store that cuts: one number for each value, the recipe equal to the own numbers, the output after the input, the end positions that the cutter gives, no number twice in the store and none at or above `next_piece`, a text of more than 256 pieces in two runs, a text that is not cut with no column value, `r_piece` and the words fields empty), `the_switch_is_taken_at_open`. The counter tests of step 1 (`next_piece_survives_a_reopen`, `..._a_crash`, `..._missing_or_wrong_in_a_payload`) now count real pieces: the numbers they expect come from the store's cutter. The crash test also reads every span, the export and the summary after each crash, against a store that had no crash and cut nothing.
- `crates/core/tests/model.rs`: `model_cut`. 24 new seeds (5000 to 5023) with the switch on, with drops, deletes, traces that grow, reopens (one in four with the switch off: the store then holds texts of both kinds), crashes with a replay of the write log, read-only stores and exports loaded into a new store. The reference knows nothing of pieces and did not change. The generator makes long texts (`Gen::cut_text`) and, at each commit, queries for the words on the two sides of a cut of a live text (`Gen::cut_needles`: the store's cutter says where the cuts are). One run alone:

| What `model_cut` made and asked | Count |
|---|---|
| Long texts made by the generator | 845 |
| Of them cut into 2 pieces or more | 505 |
| Pieces of all of them | 2,112 |
| Of them with end bytes | 336 |
| Of them that start with an earlier long text | 219 |
| Of them that end with a word too long to index | 139 |
| A phrase over a cut: asked, found a span | 496, 496 |
| Words over a cut (each part a phrase): asked, found | 240, 240 |
| `contains` over a cut (inside a word at both ends): asked, found | 257, 251 |
| `prefix` over a cut: asked, found | 241, 240 |

Every one of the 1,234 counts was the count of the reference. These queries also go into the filter trees, the trace queries and the aggregates of the case (one text query in five). The counts move by about 1% from run to run (837 long texts in an earlier run of the same code); the cause was not looked for.

The test fails when a count is under its floor. The other tests of the file take the same random numbers as before (`Cfg::cut` is off for them), so their cases did not change (D88).

**Planted bugs.** 38 bugs, planted one at a time by a script (`results/anu72-step2/plant.py`, 62 minutes); the result is `results/planted-bugs-anu72-step2.jsonl`. **All 38 failed a test.** Each bug ran four sets of tests: `unit` (the unit tests of `cut.rs`, `span.rs`, `tokenizer.rs`), `pieces` (`tests/pieces.rs`), `model_cut`, and for a bug in the cutter also the bench's `cut_rules` (the bench has no copy of the cutter, so its test must fail too).

| Bugs | What | Caught by |
|---|---|---|
| 1 to 3 | The three cutter bugs of the bench: a cut inside a word, a cut right after a backslash, a middle piece of 7 positions | 1 and 2: all four sets. 3: `unit` and the bench's `cut_rules` (7 positions change no answer today; the rule is for the stitches of step 3) |
| 4 to 9 | A cut inside a character; an end of 257 bytes taken off; the end position of a piece one too high; no forced cut; a cut before a quarter of the target; a run of 257 numbers | all by `unit`; 4 also by `model_cut` and the bench; 6, 8, 9 also by `pieces` |
| 10 to 16 | The write: no end bytes stored; `o_in` says "a gap follows"; a text under 256 bytes is cut; the output takes the numbers of the input; no recipe; the counter does not move; the replay of the write log does not cut | all by `pieces` (the columns test, the counter tests, the crash test); 10 to 14 also by `unit`; 10 also by `model_cut` |
| 17 to 22 | The read: a text is its first value only; **a preview is read from the first value only** (bug 15 of step 1, NOT caught then); a text or a preview without the end bytes; a preview that counts bytes, not characters; a preview that does not stop | each by `unit`, by `a_cut_text_reads_back_everywhere` and by `model_cut` |
| 23 to 25 | The positions over many values: a word 1 position long; no end mark; the store indexes with the plain analyzer | 23 and 24 by all three sets, 25 by `pieces` and `model_cut`. In step 1 only unit tests could see these: no store held two values of one text |
| 26 to 38 | The other 13 bugs of build step 1, planted again (this step changed the code around them) | all, by the tests that caught them in step 1 |

- The first run found one weak test: bug 6 (the end position of a middle piece one too high) failed only the unit test. `the_columns_say_what_the_document_has` took the end positions it expects from the cutter itself, so the wrong number was on both sides. It now tokenizes each stored value alone and adds up the positions. The bug was planted again: the test fails.
- `model_cut` alone catches 13 of the 25: every bug that changes a text, a preview or an answer. It cannot see a wrong column value (bugs 6, 9, 11 to 15): nothing reads these columns before step 3. The columns test is what holds them until then.
- The script of step 1 (`results/anu72-step1/plant.py`) does not fit the code any more (three of its code lines changed). `results/planted-bugs-anu72-step1.jsonl` stays as the record of that step.

**Bytes.** One load each of `bench/magpie/run.sh <data> zstd9-b1048576` (the load, then the extra load) with the switch off and on, then `disk::parts` on each store. Source: `results/anu72-step2/parts-<data>-<off|cut>.json`, summed in `results/anu72-step2/bytes.json` (made by `bytes.py` in that folder). Points are percent of the raw bytes.

| | `small`, off | `small`, cut | `dev`, off | `dev`, cut |
|---|---|---|---|---|
| Raw bytes | 1,132,541,551 | | 3,147,583 | |
| Store bytes | 604,991,998 | 614,884,799 | 2,604,121 | 2,640,565 |
| Store / raw | 0.5342 | 0.5429 | 0.8273 | 0.8389 |
| Texts cut (with a recipe): input, output | 0 | 388,942 and 525,680 | 0 | 719 and 1,235 |
| Of them one piece | 0 | 180,363 and 458,437 | 0 | 220 and 851 |
| Pieces | 0 | 1,354,354 | 0 | 3,654 |
| Texts with end bytes | 0 | 3,249 (1 byte each) | 0 | 9 |
| Values of `input`, of `output` | 809,982 and 809,982 | 1,182,440 and 877,256 | 1,331 and 1,331 | 2,614 and 1,748 |
| Word lists, span lists, positions of `input`, `output`, `error` | 299,420,036 | 299,420,036 | 1,810,118 | 1,810,118 |
| `p_in` + `p_out` (own piece numbers) | 150 | 2,159,179 | 28 | 7,667 |
| `o_in` + `o_out` (end positions) | 150 | 3,538,306 | 28 | 9,620 |
| `r_in` + `r_out` (recipes) | 150 | 2,159,179 | 28 | 7,667 |
| Stored spans on disk | 183,767,515 | 185,794,340 | 463,691 | 475,174 |

What the cut costs with no gain, switch on minus off:

| | `small` | `dev` |
|---|---|---|
| The store | +9,892,801 bytes, **+0.87 points** | +36,444 bytes, +1.16 points |
| Own piece numbers (`p_in`, `p_out`) | +2,159,029, 0.19 points | +7,639, 0.24 points |
| End positions (`o_in`, `o_out`) | +3,538,156, 0.31 points | +9,592, 0.30 points |
| Recipes (`r_in`, `r_out`) | +2,159,029, 0.19 points | +7,639, 0.24 points |
| All columns of pieces | +7,856,214, 0.69 points; 5.8 bytes for each piece | +24,870, 0.79 points; 6.8 bytes for each piece |
| The many values (stored spans on disk) | +2,026,825, 0.18 points; 1.5 bytes for each piece | +11,483, 0.36 points; 3.1 bytes for each piece |
| The index of the text | 0 | 0 |
| The rest (the traces index: other blocks from load to load) | +9,762 | +91 |

- **The recipe costs what the own numbers cost, to the byte**, because the two columns hold the same values in this step. With pointers the recipe is longer than the own numbers; the bench measured it (design 2.4).
- **`o_in` and `o_out` are the largest part**: one value for each piece, and almost no two are equal (two can be equal: a last piece with no word in it, only signs, ends at the position of the piece before it; the second review showed it with a text of 8 words and 9,000 dots; the text still reads back right). The piece numbers are one value for each text (a run).
- **70% of the cut texts of `small` are one piece** (638,800 of 914,622). Each still has three column values and a number. A text of one piece can be a pointer in step 3 (the same output again), so it keeps its recipe; if that shows to be rare, "one piece and no pointer: no recipe" would save a part of the 0.69 points. Not decided.
- The estimate of the design (2.4: `p_in` + `p_out` "at most as many values again as `p_first`") is now measured: 0.19 points on `small`, where the bench had 0.29 points for `o_in`, `o_out` and `p_first` together. The two are not the same thing to compare: the bench counts only NEW pieces, this step counts every piece.
- **So step 3 starts 0.87 points behind on `small`** before a pointer saves anything. The bench had `small` at 0.457 to 0.430 with pointers and no stitches (F54), and 0.5 points larger than today with stitches of 8 positions (F57). The numbers of this step do not change that picture: they are the same columns, now measured in the real store with every piece counted.

**Times: not measured.** The rule of the step: with the switch OFF, no load and no query more than 5% slower than `main` at `7e3904b`. The code that a store of the product runs changed in four small places: `to_doc` takes one more argument (no cutter), the writer calls `number_pieces` for each span (two empty loops), a read of a text also asks the document for its end bytes (one more pass over the field values of the document), and a queued span holds 8 bytes more. The run, on a quiet machine on AC power, in one session: `results/anu72-step2/timed.sh <this checkout> <a checkout of 7e3904b> [<a checkout of 010ccec>]`. It reads `heavy` first, 5 rounds (Q8 and Q21b: F56 says why), then `small`, `real-swe-smith`, `real-wildchat` and `small live`, 2 rounds each; then the switch on against off, for information. The script was checked for syntax only. The loads of this section ran on a busy machine: no time of them is a result.

**What did not hold in the design.** The eight differences are in `docs/DESIGN-PIECES.md` section 10, under step 2. The ones that matter most:
1. Rule 2 of the cut (a known end piece) is not in the core. It needs the table of the trace, which comes with the pointers. The bench keeps it.
2. With no table, the caller's thread makes the values of the text fields; the writer thread adds only the numbers. The design has the values on the writer thread: that is for step 3.
3. An `upsert` gives the new version new piece numbers. "The same numbers again" has no use before a span can point to a piece.
4. The model test has the cut in seeds of its own, so that the old cases and their planted bugs stand (D88).
5. The switch is reached by an environment variable, so that the stress tool, the bench and the packages can run with it.

**The stop rule of the step did not fire.** No text read back wrong and no answer differed, in any of the runs above. Nothing was found in Tantivy's handling of many values of one field: the next value starts at the largest end of the one before plus 1 (`index_text`), a stored document gives its values in the order they were added, and a merge keeps the order of the values of a column (F48). The tests commit several times and close the store, which waits for its merges, before they read the files; how many merges ran in them was not counted.

**Not done.**
- No time measured.
- S3 on MinIO: not run (no binary on this machine). The server's other tests ran with the switch off and on.
- Bytes on `heavy` and on the real data sets: not measured (the data sets are not on this checkout). `small` and `dev` are made-up text.
- The bench still has `p_first` (design 2.1 asks for the runs of `p_in` / `p_out` in `Table::num`).
- Nothing of step 3: no table, no pointer, no words list, no `r_piece`, no stitch, no adoption.

**Limits.** One machine, busy during the runs. Bytes from one load each (two loads of one build differ by 4 to 11 KB, F56). The crash runs had fewer acknowledged writes than those of step 1 (137 to 284 against 416 and 487): the texts are 8 times longer and the machine was busy. The long texts of the model test and of the crash test are made-up words; the mixed texts of `tests/pieces.rs` and `cut.rs` have 13 fixed parts in 9 scripts.

**Decisions: D84 to D88.**

**After the merge into the main line: all suites again, and a second review** (2026-12-01).
- All suites on the merged code, each log read. Switch off: core 171 passed, server 54 (S3 tests skipped there), S3 on MinIO 8 of 8, Node 270, Python 24, the end-to-end test of the server, the Mastra adapter, the bench checks (22 of 22, live 12 of 12, Node 9, Python 9), the import proof, the crash test (20 kills each, disk and os, pass), the big trace, 0 warnings. Switch on (`MAGPIE_TESTING_CUT_TEXTS=1`): core 171 passed, server 54, **S3 on MinIO 8 of 8** (not run before), the bench checks 22 of 22 and live 12 of 12, the crash test with `--cut`: 20 kills each, 0 of 727 (disk) and 0 of 927 (os) acknowledged writes lost.
- A second review by another model (read-only, with scratch tests of its own): **no data loss and no wrong answer found.** It ran the read tests, `model_cut` (24 seeds), 1,000 mixed texts of its own, a merge of nine commits into two segments and a purge, and it planted bugs 6, 18 and 33 again: all three caught. It found two test gaps and two wrong sentences:
  - no test said that a merge ran before the columns were read: `the_columns_say_what_the_document_has` now makes nine commits and fails when no merge ran;
  - no test for the counter after a stop between the two commits of a delete: `next_piece_survives_a_crash` has that case now (the other trace reads back, the number stays, the next pieces take new numbers);
  - "no two values of `o_in` are equal" was false (a last piece of signs only): corrected above;
  - "half of the cut texts are one piece" was 70%: corrected above.
- The review also notes: the environment variable of the switch is in every build, so a process with `MAGPIE_TESTING_CUT_TEXTS=1` cuts texts (D85 says so). Such a store reads back right with any build of this schema; it is larger, not wrong. The variable goes away when `Options::pieces` is real (build step 3).
- Not checked by the review: HTTP, Node, Python, S3, the full crash runs (all in the suites above), texts of 4 GB or more, the bytes of a store with the switch off against the build before (the timed run compares the sizes).
- **Times: measured later the same day (the next paragraph).**

**Times of build step 2** (2026-12-01; `results/anu72-step2-timed/`: the result files of each round, `run.log`, the script that started the run; made by `results/anu72-step2/timed.sh`). One machine, AC power, no build running; a review agent that only reads files ran at the same time. Back to back in one session, `bench/magpie/run.sh <profile> zstd9-b1048576`; 51 runs, every answer right in each. A query time is the median of 7 warm runs.

*(a) The switch off (every store of the product) against `main` before this step (`7e3904b`), and against the code before step 1 (`010ccec`).* The rule: no load and no query more than 5% slower.

| Data | Rounds | Load, new / old | Store, new minus old | Query ratio from the medians over the rounds | More than 5% slower in every round |
|---|---|---|---|---|---|
| `heavy` | 5 | 0.972 to 1.027 | -330 to +514 bytes | 0.954 to 1.035 | none |
| `heavy`, against the code before step 1 | 5 | 0.967 to 1.073 | +6,524 to +7,268 bytes | 0.980 to 1.032 | none |
| `small` | 2 | 0.957, 0.999 | -3,180 and +1,407 bytes | 0.933 to 1.104 | Q1 (0.0056 ms to 0.0062 ms) |
| `real-swe-smith` | 2 | 0.952, 1.000 | +415 and -459 bytes | 1.003 to 1.068 | none |
| `real-wildchat` | 2 | 0.997, 0.992 | -20,361 and -16,123 bytes | 0.980 to 1.041 | none |
| `small live` | 2 | 1.077, 1.004 | -2.1 MB and +3.9 MB | 0.943 to 1.114 | none |

- **The rule holds**, with one cell to say: Q1 on `small` (the count of a rare word) is 10 and 11% slower in its two rounds, 0.6 microseconds. The same query is 1 and 13% slower on `real-swe-smith`, and not slower on `heavy` and `real-wildchat`. A time under 0.01 ms moves by 10 to 20% from run to run (F56). Not looked into further.
- **The two queries of F56 are settled.** Q8 on `heavy` against the code before step 1: 0.983 by the medians, 0.954 to 1.003 in the five rounds. Q21b: 0.987. The code of step 1 itself, measured again in this session against the code before it: Q8 0.979, Q21b 1.034. So the "5% slower" of F56 for Q8 is not there in a second session with the same two builds: it was not a cost of the format. (What moved it in the first session is still not known.)

*(b) The switch on (texts cut, every piece own) against the switch off, this build. For information: no store of the product runs like this.*

| Data | Load, on / off | Store, on minus off, points of raw | Queries, ratio from the medians | More than 5% slower in both rounds |
|---|---|---|---|---|
| `heavy` | 1.152, 1.143 | +0.39 | 0.951 to 1.144 | Q4 (a whole trace, all fields): 1.149 and 1.138 |
| `small` | 1.043, 1.014 | +0.79 | 0.975 to 1.044 | none |
| `real-swe-smith` | 0.982, 0.967 | +0.71 | 0.999 to 1.137 | Q4: 1.147 and 1.127 |
| `real-wildchat` | 1.014, 1.021 | +0.82 | 0.858 to 1.015 | none |
| `small live` | 1.070, 1.001 | +0.89 | 0.918 to 1.038 | none |

- **A load of long texts costs 15% more** (`heavy`: 46 s to 53 s). The other loads: 0 to 7%. The stop rule of the design for the default (step 4) is 20% on a data set with few repeats.
- **A read of a whole trace costs 13 to 15% more** where texts are long (Q4 on `heavy` and `real-swe-smith`): a text is put together from many values. No other query is slower in both rounds.
- The store with the switch on is 0.39 to 0.89 points larger, with no gain yet (as measured above for `small`).

**Limits of the times.** One machine, one session, 2 rounds for most runs.

## F59. Pieces, bench step 1f: smaller than today on all seven data sets, with phrase searches at 0.06 to 1.38 times today's time; the count of one word and "letters inside a word" are fixed

**Status: MEASURED in the bench** (throw-away indexes, not a store). **Not built in the store.** Date: 2026-12-01. Ticket ANU-72. Code on `main` at `d14c920`, on the core of build step 2. One machine, AC power, no build running (a review agent that only reads files ran at the same time), one thread.
Files: bytes, checks, counted work: `results/pieces-1f-*.json`, tables `results/pieces-1f-TABLES.md`; where the bytes of a pointer go, by class: `results/pieces-1f-classes-*`; other stitch sizes and gaps: `results/pieces-1f-stitch-*`, `-gap-*`; planted bugs: `results/pieces-1f-planted-bugs.jsonl`; times: `results/pieces-1f-time-*.json`, `results/pieces-1f-words-*.json`, table `results/pieces-1f-time-TABLES.md`, order of the runs `results/pieces-1f-time-run.log`. The files `results/pieces-1f-rough-*` are clocks of a busy machine: NOT timed results.

**The rule of step 1f** (what changed against step 1e, F57).
- A span gets a stitch (8 positions on each side) only the first time two pieces meet in its trace and hour. A later span with the same seam is found through the list of the second piece and its recipe.
- A run of repeated pieces under 512 bytes, in a text that has other pieces too, stays own text.
- The count of one word (`Word`): the lengths of the lists say when every span of a segment has the word.
- Letters inside a word (`Inside`): one walk of the word list for each text field, then a look-up in the words field.

**Bytes: store / raw, zstd 9 and 1 MB blocks.**

| Data set | Today | Step 1d | Step 1e | Step 1f | 1f minus today, points |
|---|---|---|---|---|---|
| `heavy` | 0.423 | 0.242 | 0.253 | 0.246 | -17.7 |
| `small` | 0.440 | 0.413 | 0.445 | 0.420 | -2.0 |
| `real-swe-smith` | 0.330 | 0.289 | 0.295 | 0.292 | -3.8 |
| `real-wildchat` | 0.591 | 0.577 | 0.581 | 0.578 | -1.3 |
| `real-lmcache-new` | 0.372 | 0.340 | 0.345 | 0.343 | -2.8 |
| `real-lmcache` | 0.268 | 0.041 | 0.051 | 0.041 | -22.7 |
| `real-swe-smith-full-history` | 0.247 | 0.050 | 0.066 | 0.051 | -19.6 |

Where the bytes of `small` went: only 46% of its seams are the first of their two pieces, so the stitches fall from 3.24% to 1.45% of raw; the copy rule removes 13,683 gaps of 4,096 positions (1.0 point). Still paid: the gap costs 0.56 points on `real-swe-smith`; the words fields are the largest cost of pointers (5.1% of raw on `small`).

**Checks.** Every text read back equal; 0 wrong answers and 0 wrong counts on all seven data sets; in the timed run, 0 runs with a wrong answer. 15 planted bugs caught (two of them by few needles); the 31 bugs of step 1e are still caught.

**Times: time with pieces / time today**, the index and the search of step 1e and of step 1f, each against its own control, in one session.

| Data set | Phrase kinds, the 50 newest spans: 1e | 1f | Phrase kinds, the count: 1e | 1f | Letters inside a word, the count: 1e | 1f |
|---|---|---|---|---|---|---|
| `heavy` | 0.37 to 1.26 | 0.32 to 1.35 | 0.21 to 1.30 | 0.22 to 1.44 | 1.59 | 0.99 |
| `small` | 0.56 to 1.46 | 0.42 to 1.38 | 0.47 to 1.59 | 0.42 to 1.48 | 1.95 | 0.95 |
| `real-swe-smith` | 0.75 to 1.13 | 0.75 to 1.13 | 0.53 to 1.18 | 0.69 to 1.18 | 1.24 | 0.85 |
| `real-wildchat` | 0.79 to 1.12 | 0.83 to 1.20 | 0.68 to 1.19 | 0.71 to 1.31 | 1.37 | 1.00 |
| `real-lmcache-new` | 0.82 to 1.28 | 0.90 to 1.28 | 0.76 to 1.41 | 0.74 to 1.40 | 1.25 | 0.86 |
| `real-lmcache` | 0.10 to 1.35 | 0.06 to 1.37 | 0.08 to 1.54 | 0.05 to 1.58 | 1.42 | 0.87 |
| `real-swe-smith-full-history` | 0.18 to 1.03 | 0.08 to 1.00 | 0.11 to 1.03 | 0.06 to 1.00 | 1.38 | 0.84 |

- **Phrases: the smaller index costs no time.** The slowest kind is the same as in step 1e (a phrase over a whole own piece with a pointer piece on one side, or a phrase of 10 positions or more): 1.00 to 1.38 for the list, 1.00 to 1.58 for the count. The goal "no phrase kind above 1.5 times today" holds for the list on all seven; for the count it does not hold on `real-lmcache` (1.58; step 1e: 1.54).
- **Words, the list:** 0.99 to 1.18.
- **The count of a word that is in most spans**, `real-wildchat` (one needle): 376 times today with the query of steps 1d and 1e, 0.5 with `Word`.
- **The count of a rare word: still 1.17 to 2.10 times today** (0.03 to 0.14 ms summed over the needles of a data set: microseconds each). Not fixed. A guess, not measured: four look-ups in word lists in place of two.
- **Letters inside a word: fixed**, 0.84 to 1.00 (before: 1.24 to 1.95). Cost: the reader keeps the words that only the words field of a segment has (up to 125,706 of 264,688 words on `real-swe-smith`; the bench agent gives up to 0.19% of raw).

**A stitch of 4 positions** (rough clocks only): `small` at 0.413, but phrases of 7 to 9 positions over a seam at 1.3 to 2.8 times today on `real-lmcache-new`. Not taken.

**What the bench cannot say** (found by the design work for the store, `docs/DESIGN-PIECES.md` version 3): the bench has piece numbers that grow with the document numbers, and a store does not keep that after a merge; and with one stitch in the first span only, an `upsert` of that span would lose the seam for the later spans. So the rule of the store is not the rule of this step as it is: the design sets it, and its bytes must be measured again in the store.

**Limits.** One machine. Throw-away indexes, no deletes, no `upsert`, no merge that changes the order of documents. The bench's needles. `contains` with several pieces and `prefix`: not in the bench.

**Decision: D89.**

## F60. Pieces, build step 3, gates 1 and 2: schema 11 is in the store with nothing in it, the gap is 64 positions with a guard, and an exact scan search gives today's answers on every cut text

**Status: BUILT and TESTED. Bytes MEASURED. Times NOT measured** (the commands are at the end). Date: 2026-12-01. Ticket ANU-72. Base: `main` at `5220396`. Design: `docs/DESIGN-PIECES.md` version 4, section 13, gates 1 and 2. Decisions D90 to D96. One machine.

**What it is.** The first two of the six gates of build step 3 ("keep a repeated piece of text once"). They make no pointer. No store of the product changes what it does: no text is cut, `Options::pieces` still does nothing, and both new searches are behind test switches. Gates 3 and later (pointers, the table, held writes, the rebuild, the fast search) are NOT built: the review blocked them, and version 5 of the design is being written.

- **Gate 1** puts the file format of the pointers into the store before the code that uses it (schema 11), makes the gap between two runs of pieces small (64 positions, with a guard), and adds the helpers that the next gates test with.
- **Gate 2** builds the exact, slow search that will be the reference of the fast search: for a span with a cut text it puts the whole text together and runs today's query on it. With every piece still own, today's search knows the right answer for every span, so the scan can be proved against it now, before a pointer exists.

**What was built.**

| Part | Gate | Where | What it does |
|---|---|---|---|
| Schema 11 | 1 | `crates/core/src/span.rs` (`schema`, `f::PIECE_STITCHES`, `f::PIECE_PREVIEWS`, `SCHEMA_VERSION`) | Four more fields on span documents, the last four of the schema, empty in every document: `x_in`, `x_out` (words with positions, no fieldnorms, not stored; the tokenizer name is `raw`, because every value will be given as tokens) and `pv_in`, `pv_out` (stored only). `Fields` has a handle for each field of pieces. A store of schema 10 is refused at `open` |
| The gap of 64 | 1 | `crates/core/src/tokenizer.rs` (`GAP`) | An empty value of a text field (a gap between two runs of own pieces) takes 64 positions, not 4,096. No store has an empty value |
| The guard | 1 | `Store::build` in `crates/core/src/query.rs` | A part of a text query that leaves out 64 positions or more between two words that follow each other is refused (`InvalidQuery`). 63 are answered. A position is left out where the query has a word too long to index |
| The size limit | 1 | `MAX_PHRASE_POSITIONS` in `query.rs` | Still 4,096 positions (D82), now a number of its own. It is checked before the guard |
| The identity of a piece | 1 | `crates/core/src/cut.rs` (`PieceId`, `PieceHasher`), `testing::PIECE_HASH` | A hash of 128 bits (two SipHash values with keys of their own, in memory only) and the length. The hour, the length and the bytes go into the hash. A hash of a cut text over its pieces and its end bytes. A test hook gives chosen pieces one hash. **No writer calls it yet** |
| The list of pieces | 1 | `crates/core/src/scan.rs` (`pieces_of`), `testing::pieces_of` | For every live span, read from the index and not from the writer's memory: the own numbers, the end positions and gaps, the recipe, the pointers (`r_piece`), the words of W, the slots with a stitch, the stored preview, the lengths of the values, the end bytes |
| The query of the store on another index | 1 | `testing::query` | Gives the index query that `Store::build` makes for a filter, so that a test can run it on documents made by hand |
| The test feature | 1 | `crates/core/Cargo.toml` (`pieces-default`), `testing::PIECES_DEFAULT` | `Options::default().pieces` is true, and every store starts with the cut switch on. For runs of whole suites |
| The release check | 1 | `.github/release-check.sh`, the three workflows | Refuses a built library or a wheel that has the mark of the test feature, and a `Cargo.toml` that turns it on. Both release workflows run it. The CI job `a_release_refuses_the_test_feature` proves it |
| The scan search | 2 | `crates/core/src/scan.rs` (`Scan`), `Store::build` | With the switch on, each part of a text condition on `input` and on `output` is today's query, wrapped. In a segment, today's query is asked first. Its answer stays for the spans with no cut text in the field. Each live span with a cut text is answered by a scan alone: its whole text is read from its stored document (all values, then the end bytes), put into a small index in memory with the store's schema and the analyzer of the text fields, and the same query runs on it |
| The switch | 2 | `testing::SCAN_SEARCH`, `testing::scan_search`, `MAGPIE_TESTING_SCAN_SEARCH=1` | Per thread for a store that the thread opens; on the store itself, so that it also holds for the query of a delete by filter, which the writer thread builds; can be changed for one open store |
| The counts of the scan | 2 | `testing::scan_read`, `testing::text_sum` | For each store: the stored spans the scan read, the bytes of their texts, and a sum over the texts |
| The bench's schema | 1 | `bench/magpie/src/pieces/index.rs` | The bench takes the store's `x_in` and `x_out` and changes their options in their place (its own tokenizer), as it does for the words fields. It keeps its own gap of 4,096 positions: no number of the bench changes |

**Why no answer changes in gate 1.** Every document is written as before: the four new fields get no value, and no store writes an empty value, so the smaller gap is in no index. One query is new as an error: a part with 64 or more words too long to index (256 bytes or more each) in a row between two of its words. It was answered up to 4,095 positions and is now refused. With 63 it is answered as before, and it finds the text that has those words (tested on a store).

**Why the guard is at 64.** On documents made by hand (the store's schema and analyzer; two runs of words with an empty value between them), Tantivy's own `PhraseQuery` and `RegexPhraseQuery` with `n` positions left out between a word before the gap and a word after it were run for `n` from 0 to 69. They match over the gap at `n` = 64 and at no other `n`. With a word too long to index on both sides of the gap, the first match is at 66. So a query that leaves out fewer than 64 positions cannot match over a gap, and the guard refuses the rest (`a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam`).

**Why the scan gives today's answer.** The cut does not change the words and positions of a text (F58: the words of the pieces, one after the other, are the words of the text). So today's query on the whole text of a span, alone in a small index, matches when today's query matches the span in the store. The scan uses no second copy of the match rules: `prefix("fund")` does not find `refund`, two words at one position stay two requirements, and the count of the words that patterns match is Tantivy's. The limit of that count (16,384 words in a segment) cannot give another error than today: today's query is asked first for the segment, and the small index holds words of that segment only.

**What no answer can show.** Two bugs that the design asks to plant in the scan change no answer: a scan that leaves out the end bytes of a text, and a scan that puts a space between two values. The end bytes hold no word, and a cut is never inside a word. So the scan counts what it put together, and a test compares the count, the bytes and a sum over the texts with the texts it wrote (`the_scan_reads_each_cut_text_whole`). Both bugs are caught there and nowhere else.

**Tests, the switches OFF** (every store of the product). All on the final code of this step, on this machine. Each result was read from its log, not from an exit code.

| Suite | Command | Result |
|---|---|---|
| Core: unit, smoke, model, the others | `cargo test --release -p magpiedb -- --test-threads=4` | 181 passed, 0 failed, 11 ignored (the ignored ones are tools that need a store or a file). The model test: 19 of 19. `tests/pieces.rs`: 21 of 21 (13 before). The unit tests: 57 (55 before) |
| Server | `cargo test --release -p magpie-server` | 54 passed, 0 failed (S3: next row) |
| S3 on MinIO | `MINIO_BIN=/tmp/magpie-anu67/minio S3_TESTS=require cargo test --release -p magpie-server --test s3` | 8 passed, 0 failed |
| Node package | `(cd bindings/node && npm ci && npm run build && npm test)` | 273 passed, 0 failed (270 before; the three new shared examples) |
| Python package | the command of `docs/agents/commands.md` | 24 tests, OK |
| The 8 checks through Node and Python | `node bench/node/run.mjs dev`, `python bench/python/run.py dev` | 9 lines `ok=true` each, 0 `ok=false` |
| Benchmark answers, `dev` | `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks right (Q1 to Q8, Q12 to Q23) |
| Benchmark answers, `dev`, live | `bench/magpie/run.sh dev zstd9-b1048576 live` | 8 of 8 queries and 4 of 4 live checks right |
| Benchmark answers, `small` | the same with `small` (the load of the byte compare) | 22 of 22 right, with this branch and with `main` at `5220396` |
| Import proof | `bench/import/run.sh dev 256` | 8 of 8 checks right, the export of the imported store equal to the export of the direct load (same sha256), 0 lines refused |
| Crash test | `magpie-stress crash --durability disk --n 20`, `--durability os --n 20` | pass, pass: 20 kills each (7 and 9 between the two commits), 0 of 416 and 0 of 1,031 acknowledged writes lost |
| The bench of ANU-72 | `cargo test --release -p magpie-bench`; `DATA=$PWD/data bench/magpie/pieces1e.sh dev` | 11 passed, 0 failed; exit 0, every check of the result file right (0 needles with a wrong answer; Q1, Q2, Q3 and Q12 right) |
| No warning | `cargo check --workspace --all-targets` | 0 warnings, 0 errors |
| The release check | `.github/release-check.sh --self-test` | pass: the Node binding built without the feature is accepted, built with `--features magpiedb/pieces-default` it is refused; also after `strip -x`. A file that is not there: exit 2 |

**Tests, the cut switch ON** (`MAGPIE_TESTING_CUT_TEXTS=1`, `CUT=1`, `--cut`), **and the cut switch with the scan search ON** (also `MAGPIE_TESTING_SCAN_SEARCH=1`: every text condition of every test is then answered by the scan for each span with a cut text).

| Suite | Cut on | Cut and scan on |
|---|---|---|
| Core, the whole suite | 181 passed, 0 failed, 11 ignored | 181 passed, 0 failed, 11 ignored. The scan then answers in the privacy test, the mask test, the previews, the exports and all 19 model tests |
| Server | 54 passed, 0 failed | 54 passed, 0 failed |
| S3 on MinIO | 8 passed, 0 failed, in two of three runs. In the first run `gc_and_a_slow_reader` failed: "POST /v1/purge: Connection reset by peer". See "Bugs found" below | 8 passed, 0 failed |
| Node package (`npm test`) | 273 passed, 0 failed | 273 passed, 0 failed |
| Python package | 24 tests, OK | 24 tests, OK |
| The 8 checks through Node and Python | 9 lines `ok=true` each | 9 lines `ok=true` each |
| Benchmark answers, `dev` | 22 of 22 right | 22 of 22 right |
| Benchmark answers, `dev`, live | 8 of 8 and 4 of 4 right | 8 of 8 and 4 of 4 right |
| Import proof, `dev` | 8 of 8 right, the two exports equal (the sha256 of the run with the switches off), 0 refused | the same |
| Crash test, disk | pass: 20 kills (7 between the two commits), 0 of 312 lost; 2,097 texts cut into 7,476 pieces | pass: 20 kills (2 between the two commits), 0 of 279 lost; 1,957 texts, 7,095 pieces |
| Crash test, os | pass: 20 kills (8 between), 0 of 792 lost; 5,306 texts, 19,612 pieces | pass: 20 kills (2 between), 0 of 311 lost; 2,097 texts, 7,476 pieces |

The six crash results are in `results/anu72-step3/stress-crash-<off, cut, cutscan>-<disk, os>.json` (the line that the tool printed; its own files had a temporary tag and are not kept). The result files of the benchmark runs and of the import proof were written outside `results/`: their times are from a busy machine and are not results.

With the scan search on, the S3 test `cache_stays_under_its_limit` fetched 324,598,783 bytes from the bucket for its 120 searches (10,313,962 with the cut switch alone): the scan reads every stored span with a cut text. This is the cost the design names for the scan, seen once; it is a count of one run, not a measurement.

**The model test: every text query two times** (`check_scan`, `crates/core/tests/model.rs`). After the reference agreed with today's search, each query that has a text condition anywhere (a count, a list, a list by pages, a trace query with span conditions or a root condition, an aggregate, a session query, a sum of scores) runs again on the same store with the scan search on, and the answer must again be the reference's. This holds for all 19 model tests; only the stores of `model_cut` have cut texts, so only there does a scan read a stored span. `model_cut` alone, one run (the counts move by a few percent from run to run, as in F58):

| Mode of the text condition | Checked two times | Of them with a scan that read a stored span |
|---|---|---|
| `words` | 941 | 472 |
| `phrase` | 1,046 | 737 |
| `contains`, one piece | 607 | 403 |
| `contains`, several pieces | 534 | 354 |
| `prefix`, one piece | 300 | 254 |
| `prefix`, several pieces | 326 | 242 |
| `errorText` (in a filter with other conditions; the error text itself is never cut) | 1,242 | 217 |
| The queries over a cut of a live text (`Gen::cut_needles`): phrase, words, `contains`, `prefix` | 477, 222, 228, 214 | 467, 218, 220, 204 |
| New: one word of a cut text, as `prefix` (without its last character) and as `contains` (without its first and last) | 219, 257 | 213, 248 |

**Every answer of the scan search was the answer of today's search and of the reference. The stop rule of gate 2 (one answer that differs) was not met.** The test fails when a mode has fewer than 12 checks with a scan that read a stored span. The first run of this floor failed: the generator's own queries had 9 `prefix` queries of one word on stores with cut texts (6 with a read). So `cut_needles` now also asks for one word of a cut text, 4 times at each commit (219 and 257 above, all found a span). They take their random numbers from an `Rng` of their own: every case of build step 2 takes the numbers it had (D96).

**The other new tests.**
- `crates/core/src/cut.rs`: `the_identity_of_a_piece` (the same bytes in the same hour are one piece; other bytes, another hour, an hour before 1970 are another; 20,000 pieces have 20,000 hashes; another hasher has other keys; with the hook, two unequal pieces of one length and one hash are one piece, which is what a collision does, and of unequal length two; the hash of a text changes with the order of its pieces, with a piece less, with its end bytes, with the hour, and with the length of a piece).
- `crates/core/src/scan.rs`: `the_list_of_pieces_reads_what_the_index_has`. Documents made by hand in an index with the store's schema: a value given as tokens (`add_pre_tokenized_text`) keeps its positions in `x_in` and `x_out` (the positions 14, 15, 16, 79, 80 of one document, 35 and 159 of another, read back from the span lists); and the list of pieces gives the pointers, a recipe that is not the own numbers, a gap, the words of W, the slots with a stitch and a stored preview. A dead document is not in the list.
- `crates/core/tests/pieces.rs`, gate 1: `a_hole_of_63_64_65` (on a store and on documents made by hand; as `phrase`, `contains` and `prefix`; in `errorText`; in a filter tree and in a trace query; two holes of 63 in one phrase are answered; a word after a JSON escape, which is two words at one position, is no hole; a phrase of 100 positions is answered), `long_words_on_both_sides_of_a_seam`, `the_list_of_pieces_of_a_store` (with the cut switch: the own numbers follow each other, the recipe is the own numbers, the end positions are the cutter's, the values are the pieces; a replaced span is there once; a store that cuts nothing has plain rows). `a_phrase_has_a_limit` has new texts: few words on many positions with holes of 63, because a hole of 4,093 is now refused by the guard.
- `crates/core/tests/pieces.rs`, gate 2: `pointer_only_refund_policy` in its form with no pointer (a text that the store cuts right between `refund` and `policy`, so the two words are in two values: found by `contains("fund pol")` and `prefix("ref")`, not by `prefix("fund")`; also a query that ends with a word too long to index; each count by both searches, and the scan read each of the 7 cut texts once for each part), `escape_variants_at_one_position` (12 queries with JSON escapes: a store that cut nothing, a store that cuts, and its scan search give the same count), `the_scan_reads_each_cut_text_whole` (above; also: a dead version of a span is not read, a condition on the error text reads nothing, two parts read each text between one and two times), `a_scan_of_more_text_than_one_small_index` (one segment with 6 MB of cut text: the scan uses two small indexes), `the_scan_search_answers_every_call` (two stores with the same spans, one with the scan: counts, lists by pages with previews, trace queries with span and root conditions, an aggregate, the export with a filter, for 8 texts; then a delete by filter with a text condition: the same report, and the same spans stay).
- `testdata/query-examples.json`: three cases (63 long words in a row: answered; 64: the error; the same for `contains`). The server, Node and Python run them.

**Planted bugs.** 22 bugs of this step, planted one at a time by a script (`results/anu72-step3/plant.py`); the result is `results/planted-bugs-anu72-step3.jsonl`. **All 22 failed a test.** Each bug ran three sets of tests: `unit` (the unit tests of `cut.rs`, `span.rs`, `tokenizer.rs`, `scan.rs`), `pieces` (`tests/pieces.rs`) and `model_cut`.

| Bugs | What | Caught by |
|---|---|---|
| 1 to 3, the design's of gate 1 | The guard counts positions that are not distinct (two words at one position are taken as neighbours: the hole is -1, which wraps in a release build); the guard allows 64; the size limit follows the gap | 1: `a_hole_of_63_64_65`, `escape_variants_at_one_position`, `model_cut`. 2: `a_hole_of_63_64_65`. 3: that test, `a_phrase_has_a_limit`, `long_words_on_both_sides_of_a_seam` |
| 4 and 5, the design's of gate 1 | The hash has no length (planted as: the identity has no length); the hash has no hour | `the_identity_of_a_piece` |
| 6 to 12, more of gate 1 | The guard is off; the gap is still 4,096; the gap is 63 and the guard says 64; the hash of a text has no length of its pieces; the stitch fields keep no positions; the list of pieces has the dead documents; the list takes a slot as 16 positions | 6 and 7: `a_hole_of_63_64_65`. 8: that test, `long_words_on_both_sides_of_a_seam`, two unit tests of the analyzer. 9: `the_identity_of_a_piece`. 10 to 12: `the_list_of_pieces_reads_what_the_index_has` (10 also `the_fields_of_pieces`, 11 also `the_list_of_pieces_of_a_store`) |
| 13 and 14, the design's of gate 2 | The scan drops the end bytes; it joins two values with a space | `the_scan_reads_each_cut_text_whole` only: no answer changes |
| 15 to 17, the design's of gate 2 | The scan search takes the analyzer of the field for the query; `prefix` is run as `contains`; a candidate is left out when a query word is not in its word list | `pointer_only_refund_policy` and `model_cut` (17 also `escape_variants_at_one_position` and `a_scan_of_more_text_than_one_small_index`) |
| 18 to 22, more of gate 2 | The scan reads the dead documents; the answers of the first small index of a segment are lost when a second one starts; the scan of the output reads the input; the candidates of the output are the spans with a cut input; the error text is scanned as if it were the input | 18: `the_scan_reads_each_cut_text_whole`. 19: `a_scan_of_more_text_than_one_small_index`. 20 and 22: tests of `tests/pieces.rs` and `model_cut`. 21: `pointer_only_refund_policy` and the count of the scan |

**The 38 bugs of build steps 1 and 2 were planted again** on the code of this step (`results/anu72-step2/plant.py`; rows with `"step": 2` in the same result file): this step changed the text code of `Store::build`, the gap of the analyzer, and the queries of `Gen::cut_needles`. **All 38 failed a test again**, each by the sets of tests that caught it in F58; one (the gap of an empty value one position short) now also fails `tests/pieces.rs`.

Two things that are not bugs a test can see, said here so that nobody looks for them: a scan that keeps today's answer for a cut text too (the scan must answer alone, or a wrong scan could hide behind today's search) gives the same answers when the scan is right, and a small index with the plain analyzer differs from one with the analyzer of the text fields only by the end mark, which no query can name. The first is held by bugs 13 to 22: each of them is a wrong scan, and each fails a test, which it could not if today's answer were kept.

The first run of the script stopped while bug 11 compiled: the build was ended from outside (exit -15), with no test result. Bugs 11 to 22 ran again in a second copy of the checkout.

**Bytes: what the four empty fields cost.** One load of each data set with `main` at `5220396` (schema 10) and with this branch (schema 11, both switches off), back to back: `bench/magpie/run.sh <data set> zstd9-b1048576` (the load, then the extra load), then `disk::parts`. All answers of the four loads were right (22 of 22 each). Files: `results/anu72-step3/parts-<data set>-<main, new>.json`, `bytes.json` (made by `bytes.py`). No times.

| | `small` (1,132,541,551 raw bytes) | `dev` (3,147,583 raw bytes) |
|---|---|---|
| Store, `main` | 604,997,308 bytes (0.534194 of raw) | 2,604,209 (0.827368) |
| Store, this branch | 605,005,971 bytes (0.534202 of raw) | 2,605,666 (0.827831) |
| Difference | **+8,663 bytes: 0.0008 points of raw** | **+1,457 bytes: 0.046 points of raw** |
| Of it: `x_in`, `x_out` in both indexes (Tantivy's count by field) | 450 (5 segments in each index) | 0 (1 segment in each) |
| Of it: `pv_in`, `pv_out` | 0 | 0 |
| Of it: `meta.json` of both indexes (the schema is in it) | 1,552 | 1,552 |
| The rest | +6,661 | -95 |
| The span index alone | +926 | +776 |

**The rule of the gate (a store at most 0.1 point larger) holds on both.** The four fields cost what a schema entry costs: 776 bytes in each `meta.json`, and about 15 bytes for each empty text field in a segment. On `dev` this is 0.046 points only because the data set is 3 MB. "The rest" is in fields that this step did not change, almost all in the traces index (the lists and the stored documents of the trace summaries; `bytes.json` has every field that moved). The summaries are written in the order of the commits of a load, so two loads differ there; a second load of the same build was not made to say by how much.

**What the scan reads** (counts, no times; `crates/core/tests/scan_reads.rs`, `results/anu72-step3/scan-reads-<data set>.json`). A store that cut its texts (`CUT=1 bench/magpie/run.sh <data set> zstd9-b1048576`), each query by both searches, with the same answer.

| Query | `dev`: 1,331 spans, 1 segment | | `small`: 809,982 spans, 5 segments | |
|---|---|---|---|---|
| | stored spans read | text bytes read | stored spans read | text bytes read |
| One part: `words` of one word (rare or common), a `phrase` of three words, `contains` or `prefix` with one piece or with several | 1,954 | 2,648,036 | 914,622 | 784,495,373 |
| `words` with three words (three parts) | 5,862 | 7,944,108 | 2,743,866 | 2,353,486,119 |
| `errorText` | 0 | 0 | 0 | 0 |
| One common word, and a kind | 1,954 | 2,648,036 | 914,622 | 784,495,373 |
| One common word, and a trace id that no span has | 1,954 | 2,648,036 | 914,622 | 784,495,373 |

The 11 queries of each store gave the same count by both searches (on `small`: 102 to 20,054 spans). 914,622 is the count of cut texts of `small` (F58).

One part of a text condition reads every live span with a cut input once and every one with a cut output once, whatever the words are: there is no word filter. A span with two cut texts is read two times, and the whole stored document is read each time. A condition that picks few spans does not help when the text condition is the first of the query (the last row). This is why the scan is a reference and a way out, never the search of a store.

**What differs from the design** (version 4, section 13).

| # | The design | What was built | Why |
|---|---|---|---|
| 1 | Gate 1: "the hash of a piece and of a text, with the hook" | The hasher and its tests. It is not called by the write path | The hash is used by the table of a trace, which is gate 3. The part that stands alone is built |
| 2 | `an_equal_hash_is_not_an_equal_piece` in `tests/pieces.rs` | Its form for the helper: `cut::tests::the_identity_of_a_piece` | The store-level test needs two spans that share a piece: gate 3 |
| 3 | Planted bug "the hash has no length" | Planted as "the identity has no length" (and one more: the hash of a text has no length of its pieces). The length is also in the input of the hash, as the design says, but no test can see that: SipHash of the bytes alone already differs for other bytes | |
| 4 | Section 2.2: a text with no pointer has no recipe | Not built: a cut text still has `r_in` | It belongs to the schema of the pointers and is not in the list of gate 1. `testing::pieces_of` already takes the own numbers as the recipe when `r_in` is empty |
| 5 | The scan's count goes into `testing::WORK` | A count for each store: `testing::scan_read` | `WORK` is one array for the process, and the tests of a file run at the same time. The count must be exact for one store to catch the two bugs that no answer shows |
| 6 | Planted bugs "the scan drops the end bytes" and "joins two values with a space", caught by the listed tests | Caught only by the count of what the scan read | No answer can show them (above) |
| 7 | `long_words_on_both_sides_of_a_seam`: "the fast and the scan search agree" | Today's query on a document made by hand, and Tantivy's own phrase to show where a match would start | There is no fast search yet, and a document made by hand with a gap has no whole text for the scan |
| 8 | "A small index in memory" for each span | One small index (a batch) for the texts of a segment that fit in 4 MB together, or for one text that alone is larger (the rule of design version 7, 6.7 point 5; corrected after the review, below), made on the calling thread (`single_segment_index_writer`, hidden in Tantivy's docs; the version is pinned) | An index writer for each span would start a thread for each |
| 9 | "A query that is refused for the limit is compared by its error" | The errors are equal by construction: today's query is asked first in each segment | |
| 10 | The feature makes `Options::default().pieces` true | It does, and it also turns the cut switch on at the start of every store | The option does nothing before gate 3; without this, a run with the feature would test nothing. Gate 3 takes the cut switch away |
| 11 | "The two release workflows and the publish check of the crate get a step" | The two release workflows have it. The crate has no publish workflow: the mode `--manifests` of the script is the step for it, and the CI job runs the script | |
| 12 | Measured: the store bytes of `small` and `heavy` | `small` and `dev` | The task of this step asked for these two |
| 13 | The scan reads "every span that has a pointer" | Every live span with a cut text. A dead document is not read | Gate 2 says so. The collector drops dead documents in any case |

**Bugs found in existing code.** None. (One S3 test failed once in a run with the cut switch on: `gc_and_a_slow_reader`, "POST /v1/purge: Connection reset by peer", while two other builds and a test run used the machine. The same test passed in the run with the switches off, in the run with the scan search on, and in two more runs with the cut switch on. It was not made to fail again, so its cause is not known and nothing was changed for it. The test and the purge route are not touched by this step.))

**The review of this step, and what changed after it** (2026-12-01; a second model; these lines were added after the review, the tables above are of the code before it, commit `43427a8`). The review found no wrong answer and no lost data. It planted bugs 1, 5, 13 and 14 again by itself, and each failed its named test. Its verdict was "do not merge", for one proved defect and for gaps:

| # | What the review found | What changed |
|---|---|---|
| 1 | **A defect, proved: a batch of the scan could be larger than 4 MB.** The code added a text to the small index and then looked at the limit: a text of 3 MiB and then one of 2 MiB were one batch of 5 MiB. Every answer was right; the memory of a batch was not bounded as this section said | First the test, seen to fail (`scan_batches_are_closed_by_text_bytes`: the batches were [5 MiB with two texts], [5 MiB], [4 MiB], and one empty batch). Then the fix in `scan.rs`: the bytes are counted before a text goes into the small index; a text that would pass 4 MB closes the batch BEFORE it and is the first of the next one; a text over 4 MB is a batch alone (design version 7, 6.7 point 5). The test: inputs of 3, 2, 5, 2 and 2 MiB in one segment give [3], [2], [5], [2 and 2: exactly 4 MiB]; an output of 5 MiB, the first of its field, gives one batch and no empty one. `testing::scan_batches` gives the batches of a store as [bytes, texts] |
| 2 | Three tests were missing (the reviewer's scratch versions passed on the code) | `words_gap_guard_per_part` (ONE part of `words` with a hole inside it, `alpha-<long>-...-omega`: 63 long words are answered and find the text, 64 and 65 are refused; with spaces each is a part of its own and the query is answered; the same in `errorText`). `schema10_rejected_per_index_and_open_api` (the commit of ONE index says schema 10: a writer, a read-only store and `Store::open_on` each refuse and name schema 10; then the other index). `scan_keeps_the_word_limit_across_batches` (three texts of 2.5 MiB in one segment, so three batches, each with 3,000 words of its own: `contains("a a")` is refused by the same error of the 16,384-word limit with the scan off and on, and the scan makes no small index for it) |
| 3 | `crates/core/docs/agent-pieces.md` still said that an empty value is a gap of 4,096 positions | It says 64 (two lines there, and one comment in `tests/pieces.rs`) |
| 4 | The hash of a piece has random keys for each hasher, so the same bytes have another hash in another process | No code change: that is what the design wants (3.3, D92). One sentence in the comment of `PieceHasher` and in `agent-pieces.md`: never store this hash or send it to another process |

After these changes, on the final code: the core suite, 185 passed, 0 failed, 11 ignored in each of the three modes (the switches off; `MAGPIE_TESTING_CUT_TEXTS=1`; that and `MAGPIE_TESTING_SCAN_SEARCH=1`); `tests/pieces.rs` 25 of 25; `cargo check --workspace --all-targets` 0 warnings. The bugs of the scan (13 to 22) were planted again on the corrected code, with three new ones of the batch rule (23: the defect itself; 24: a text that fills a batch to exactly 4 MB starts a new one; 25: an empty batch before a first text of over 4 MB): **13 of 13 failed a test**; 23 to 25 fail `scan_batches_are_closed_by_text_bytes`. The result file has 25 bugs of this step now. **Not run again after the fix:** the server, S3, Node, Python, the benchmark answers, the import proof, the crash test, the counts of the scan on `small`, and bugs 1 to 12 and the 38 of steps 1 and 2 (the fix is in the scan only, behind its test switch).

The review also says, and it is so: the two test switches are read from the environment in every build of the library until the pointers come (`MAGPIE_TESTING_CUT_TEXTS`, `MAGPIE_TESTING_SCAN_SEARCH`), and the hook `testing::PIECE_HASH` is compiled into every build (it is `None` unless a test sets it). The design takes the variables away in a later gate.

**What is not done.**
- Gates 3 to 6: no pointer, no table, no held write, no rebuild, no read through owners, no stored preview, no fast search. `Options::pieces` does nothing.
- **Nothing is timed.** The rule of gate 1 (this branch against `main` at `5220396` with the switches off: no load and no query more than 5% slower) is not checked. The commands: `results/anu72-step3/timed.sh <this checkout> <a checkout of 5220396>`, about 2 hours on a quiet machine on AC power.
- The scan search is not timed and is not meant to be fast.
- The bytes of `heavy` and of the real data sets with schema 11 were not measured.
- The release check ran on macOS (arm64) only. The CI job runs it on Linux; it was not started from here.

**Limits.** One machine. The machine was busy while the suites ran (other builds and test runs at the same time): this changes no answer. Synthetic text for the bytes and for the counts of the scan. The model test's stores are small (a few hundred spans). A scan of a segment larger than one batch is tested on 6 MB, on 7.5 MB and on 19 MB of cut text (three tests), and it ran once on `small` for the counts above.

**Decisions: D90 to D96.**
**After the merge with the writer lock (F61), on `d0ffc7a`** (2026-12-01): the code of the two changes merged with no conflict. All 29 suites pass, each log read: core 187 with the switches off, 187 with the cut on, 187 with the cut and the scan search on, 187 in a build with the feature `pieces-default`; server 55 (and 55 with the cut); S3 on MinIO 9 of 9 (and with the cut); Node 273; Python 24; the bench's own tests 11; the bench checks 22 of 22 and live 12 of 12 (also with the cut), Node 9, Python 9; the import proof; the big trace; the crash test, 20 kills each: 0 of 764 (disk) and 0 of 1,024 (os) acknowledged writes lost, with `--cut` 0 of 740 and 0 of 954; 0 warnings. A second model reviewed gates 1 and 2: no wrong answer and no data loss; one defect (a scan batch could pass its 4 MB bound) and three test gaps, all closed in `be11d14`. **Times: the next paragraph.**

**Times of gates 1 and 2 together with the writer lock of F61** (2026-12-01 and 02; `results/anu72-step3-timed/`: the result files of each round, `run.log`, the two scripts for the part that was run again). `main` at `5f8e5aa` (schema 11, the guard, the scan search behind its switch, `WriterLock`, `Drained`, the fence) against `5220396` (before all of these), back to back, `bench/magpie/run.sh <profile> zstd9-b1048576`, every switch off. One machine, AC power, no build and no other agent running. 37 runs, every answer right. The first script stopped itself after 19 runs ("not on AC power": the charger was out for a moment); the rest was run again as rounds 6 to 10. A query time is the median of 7 warm runs.

| Data | Rounds | Load, new / old | Store, new minus old | Queries | Query ratio from the medians over the rounds | More than 5% slower in every round |
|---|---|---|---|---|---|---|
| `small` | 5 | 0.987 to 1.025 | -8,660 to +11,382 bytes | 22 | 0.979 to 1.051 | none |
| `heavy` | 3 | 0.957 to 1.030 | +2,247 to +2,351 bytes | 22 | 0.914 to 1.086 | none |
| `real-swe-smith` | 3 | 0.948 to 1.019 | +1,865 to +2,388 bytes | 8 | 0.907 to 1.034 | none |
| `real-wildchat` | 2 | 1.005, 0.993 | +5,008 and -23,262 bytes | 8 | 0.828 to 1.025 | none |
| `small live` | 5 | 0.952 to 1.065 (upserts each second: 18,131 to 19,766 before, 18,369 to 19,498 now) | -12 MB to +5 MB of 0.67 GB | 8 | 0.955 to 1.058 | none |

- **The rule holds** (no load and no query more than 5% slower): schema 11 with its four empty fields, the guard of the gap, and the three parts of the writer lock (one lock taken for each file made, deleted or saved) cost no time that this run can see.
- The cells over 1.05 by the medians: Q3 on `small` 1.051 (five rounds: 1.157, 1.030, 1.030, 0.978, 1.019); Q1 on `heavy` 1.086 (0.0058 ms to 0.0063 ms; 1.086, 0.987, 1.182); Q8 in the live run 1.058 (1.076, 1.101, 0.991, 0.997, 1.032). None is over in every round.
- **One thing to say about the live run: Q4 (a whole trace read) has two levels.** Old code, five rounds: 1.36, 0.99, 1.44, 0.96, 1.32 ms. New code: 1.46, 1.37, 1.36, 1.46, 1.34 ms. The old code is at the lower level in 2 of 5 rounds, the new code in 0 of 5. F56 has the same two levels for the code of that day (1.01 and 1.33 ms). The ratio from the medians is 1.037. Five rounds do not show that the new code is at the higher level more often (with 3 of 5 as the rate, 5 of 5 comes by chance in 8 of 100 tries), and they do not show the opposite. **What decides the level is not known** (each live run makes another store; both have 12 segments). To find before the default of pieces changes: it is in the list of ANU-63.

**Limits of the times.** One machine, one session in two parts. Times under 0.01 ms move by 10 to 20% from run to run.

## F61. One writer for a store folder: seven ways a second writer, or a store that closed in a failure, lost or damaged accepted data. All closed, each with a test that fails without its fix

**Status: FIXED and TESTED. Five reviews by a second model.** Date: 2026-12-01. Code at `c03d8cd`. Not a result of a benchmark: bugs of the product as it was, found while the design of pieces (ANU-72) was reviewed, and then by the reviews of the fixes. No user had them: nothing is published. One machine (macOS); Linux by the same system calls, not run; Windows not built.

**What was wrong.** "One store = one directory = one writer process" was kept only by the two writer locks of Tantivy, which an open asks for late: before them it makes the indexes of a new folder, reads the commit numbers and opens the write log. And a store that closed after a failure did not always wait for its merges.

| # | Case of `crates/core/tests/second_writer.rs` | What happened | Seen to fail without the fix |
|---|---|---|---|
| 1 | `gap` | A second writer read the commit number; the live store committed and accepted one more write; the second writer opened the write log with its old number, saw a gap, took the live store's log file for covered by the last commit and deleted it. It was then refused. After a crash of the live store the accepted write was gone | Yes: 0 spans of 1 |
| 2 | `truncate` | The same, with the second writer just before it makes the new log file, which has the name of the live store's empty current file: it cut the file after the live store had written into it | Yes |
| 3 | `stale` | A writer read the commit number, the first store committed once more and closed, the writer then got the folder with the old number: its first write got a record number that the last commit already had, and a replay after a crash left it out | Yes |
| 4 | `create` | Two writers on a new folder: one put the empty `meta.json` of a new index over the one of the other's first commit, and was refused only after that | Yes: the committed trace was gone |
| 5 | `panic` | The writer thread panicked while a merge ran. The store closed with no wait for the merge (Tantivy's drop of an index writer does not wait); a new store opened, committed and closed; the old merge then saved its `meta.json` over the new one. The next open failed: a file was missing | Yes: `FileDoesNotExist` |
| 6 | `disk-error` | The same end, when an indexing thread failed (a folder that cannot be written): Tantivy's own wait for merges returns that error BEFORE it has waited | Yes: the old merge was not refused |
| 7 | `unfinished-download` | A folder where a download of the S3 writer had not finished could be opened as a plain store, which committed; the download, run again, put the store of the bucket over that commit (reproduced by the reviewer against MinIO) | Yes |

Also found and fixed on the way: a batch whose JSON is 4 GiB or more got a wrapped length in its log record, and the next open took it and every accepted write after it for damage (`wal.rs`, `record_len`); the same cast for a trace id in the run files of the import; an S3 start on an empty folder that the new lock file made "not empty" (a bug of the first fix, found by the second review before it was merged); the public `magpie_s3::restore` ran with no lock.

**The fix: three things** (`crates/core/docs/agent-storage.md` has the rules).
1. **`WriterLock`**: a lock of the operating system on `.magpie-writer.lock`, the FIRST thing of a writer `Store::open`, held until the store is gone. Cases 1 to 4. The S3 writer takes it while it decides and downloads; `magpie_s3::restore` does its whole work under it and refuses a folder that is a store.
2. **`Drained`**: every index writer of a store waits for its merges when it goes away, also in a panic and on an error in `open`. Case 5.
3. **`Fence`**: every change of a file through the store's folder type (`IndexDir`: a file made, a file deleted, a `meta.json` saved) is refused once the store is closed, and the lock closes the fence before it frees the folder. This holds when Tantivy's wait does not (case 6).
And `Store::open` (writer, read-only, `open_on`) refuses a folder with the mark of a download that did not finish (case 7).

**Tests on the final code** (each log read): the seven cases pass; all 25 suites pass: core 173, server 55, Node 270, Python 24, S3 on MinIO 9 of 9 (with `a_download_needs_the_folder`), the same with the cut switch on (core 173, server 55, S3 9), the bench checks (22 of 22, live 12 of 12, with the cut too), the import proof, the big trace, the crash test: 20 kills each, 0 of 57 (disk) and 0 of 137 (os) acknowledged writes lost, and with `--cut` 0 of 688 and 0 of 936; 0 warnings.

**What was NOT changed, on purpose.** `Wal::open` still ends a log file at its first cut or damaged record and goes on with the next files (point-in-time recovery). A review asked for an error there; after a power loss with `Durability::Os` the unsynced end of a log can look like that, and a store must come back after a power cut. The model test's `tear_log` is that contract.

**Limits.** A file system where `flock` does not exclude (some network file systems) is not covered. A child process that inherits the open lock file keeps the lock. `close` waits, with no time limit, for a change of a file that is in work: a disk that hangs makes `close` hang (nothing is lost: the folder stays taken). Not tested: several indexing threads where one fails while another has a file open (covered by the same code, read in Tantivy 0.27, not run); a close that comes while a change of a file already holds the fence; root (the case `disk-error` says "NOT RUN" then). No time was measured: the fence is one lock taken for each file made, deleted or saved; the speed test of the next change (gates 1 and 2 of pieces) compares against `main` before this fix too.

**Decision: D97.**

## F62. Pieces, build step 3, change 3a-1: a store that has or makes pieces can read each pending span back from its write log, or from a spool; bytes that the running writer finds changed leave a mark; two bugs of `main` that lose an accepted write, found and fixed

**Status: BUILT, TESTED and TIMED** (the timed run is the last part of this section: one case of the gate is over its rule, D110). Date: 2026-12-02. Base: `main` at `4adb084`. One machine (macOS). No number of the parts before "the timed run" is a time. The design: `docs/DESIGN-PIECES.md` version 7, 3.8 and section 13, "Change 3a-1".

**What a store writes into its indexes did not change.** No rebuild, no dirty mark, no pointer, no table. A store only knows more about its own write log.

**What is built** (`crates/core/src/wal.rs`, `store.rs`; the rules for the next agent: `crates/core/docs/agent-storage.md`, "References").

1. **A reference for each pending span** (D98). The file of the log, the first byte of the span's JSON, its length, a CRC32 of these bytes: 24 bytes, on the fact of the span from `apply` to its commit. A record of spans is made span by span, with the same bytes as before (test: the bytes of serde for the whole record). A replay gives the same places: it walks the list of spans of a record with the plain reader of `serde_json`, which says where each span ends. (The first code used `RawValue`, with the feature `raw_value` of `serde_json`: that was the first finding of the review, below.)
2. **The read-back of one span**, through a file handle of its own, by a read at a place. A try that fails is made a second time with a new handle.
3. **The mark `wal/DAMAGED`** (D99). A read-back has two tries. A second try that reads the span gives the span. Else, if in one try at least the bytes came back and are not what was written (checksum; the file ends before the span; the file is gone): the store fails, and the mark is written and flushed, the file and then the folder, before the failure is reported. It names the file, the record number and the byte range. No open of the store FOLDER gets past it, a writer open or a read-only open on a path (`Store::open`); `Store::open_on`, which opens a commit on two index folders (a reader on S3), does not look for it. No open changes a file of the log folder; no log file goes while the mark is there. Only when BOTH tries fail in the read call itself, there is no mark, and the next open applies the log again.
4. **The spool** (D100), for a store with references and `Durability::None`: `spool/` in the store folder, the record and the code of the log, no flush. Emptied by every writer `open` after the writer lock and before the open makes or changes anything else (an open that cannot empty it FAILS), never read by an open, gone at each commit (a commit that cannot delete a file says so, and the store fails), in no commit point (so never on S3: the uploader copies the files that the two `meta.json` name, `crates/s3/src/writer.rs` `names`).
5. **An append that fails fails the store** (D101), under the lock of the log, and a caller that already waited for that lock is refused.
6. **A test-only call** that reads every pending span back (`testing::read_back`), and a check that does it before each commit (`testing::READ_BACK`).

**Only a store that has or makes pieces keeps references and a spool** (D98, D100; the design, 3.2 and 9). A store with the cut switch off and `next_piece` 0 keeps no reference, writes no spool, and writes the same bytes into its log as `main` (test `only_a_store_with_pieces_keeps_references`: the two log files are equal byte for byte). It does not pay nothing. What is new for EVERY store, by reading the code: one pointer more (8 bytes, empty) in the fact of every span, also in the cache of facts; for each batch one more look at the failed state under the lock of the log, and the place of the record that `append` gives back; for each span two checks in `normalize`, and its `attributes` and `events` are read by the plain reader of json.rs (after the review); every writer open looks for the mark and empties the spool folder; every open asks once in a process if the build reads a span back as it writes it. So `magpie-server import` and a bulk load with `Durability::None` write a spool only when the store cuts texts. What the references and the spool cost a store that cuts is the subject of the timed run: **not measured**.

**The read-back equivalence: no span differed, after one finding.** In the model test every store, the crash copies and the stores that an export is loaded into too, reads every pending span back before each commit, also the commits of `Store::open` (a replay), and compares it with the span that the writer thread was given: every field, the three costs bit for bit (D103). The first run failed in four cases at once: a span with `attributes: null` (or `events: null`) was `Some(null)` for the writer and `None` in its log record, because JSON has one form for both. The document was the same; no answer was wrong. `Span::normalize` now makes both not set (D102). After that, no span differed in any run of this section.

| Spans read back and compared, by kind (`testing::READ_BACK_DONE`) | `model_small` alone | `model_cut` alone |
|---|---|---|
| from the write log, `Durability::Os` | 1,152 | 1,027 |
| from the write log, `Durability::Disk` | 124 | 95 |
| from the spool (`Durability::None`) | 1,226 | 1,207 |
| in a replay (the commit inside `Store::open`) | 74 | 99 |
| of a batch larger than `max_queued_bytes` | 1,807 | 1,479 |

One run each on 2026-12-02 (`/tmp/anu72-3a1-verify/model-small-alone.log`, `model-cut-alone.log`: not kept in the repo; the command prints them: `cargo test --release -p magpiedb --test model model_small -- --nocapture`). The counts move from run to run (an earlier run of `model_small`: 1,177, 130, 1,226, 102, 1,806). Both tests fail under 30 for a kind. Every model test of the file has the check on (`model_long`, `model_retention`, `model_big_traces`, `model_deletes`, the concurrent writers), in all three modes of the suite.

**The tests by name** (`crates/core/tests/references.rs`: 17 tests, two of them the child halves; `wal.rs`: 7 unit tests, 4 of them new).

| Test | What it shows |
|---|---|
| `only_a_store_with_pieces_keeps_references` | No reference, no spool and the same log bytes for a store with no piece; references for a store that HAS pieces and makes none |
| `pending_spans_are_read_back` | For each durability: the pending spans in the order of the queue, without the versions that an `upsert` or a `delete_trace` took away; the cost as it was settled; the store gives the same spans after the commit; one batch larger than `max_queued_bytes` |
| `a_bad_checksum_at_read_back_marks_the_store` | `Durability::Disk`, two answered writes, one letter of the first changed on disk (the JSON stays good JSON). The commit fails; the store refuses writes; the mark is there, flushed, and names file, record and byte range; the log file has every byte of the second write; a writer open and a read-only open are refused with an error that names the mark and says what to do; no file of the log folder changed |
| `a_marked_store_opens_after_the_mark_is_removed` | Then the store opens by the rule of `Wal::open`: the damaged record ends its file, the write after it is given up, the commit before is there |
| `a_transient_read_failure_replays` | One read call fails: the second try reads the span. Two fail: the store fails, no mark, the next open has every answered write |
| `inflight_submit_after_partial_append_is_refused` | For the log and for the spool: the append of one caller stops after a part of its record; a second caller that already waited for the lock of the log is refused and appends nothing |
| `log_rotation_with_a_queued_tail` | For the log and for the spool: a commit while a later batch is in the queue; the file stays until the commit that holds that batch, and its spans are read back from it |
| `repair_keeps_the_references` | A child process stops between the two commits. The next open takes the traces commit back and applies the log again; the four pending spans of the replay are read back and are the spans applied |
| `second_writer_cannot_clear_spool` | A second writer (refused) and a read-only open leave every byte of the spool; the live store still reads its spans back; a commit point names no file of `spool/` or `wal/` |
| `spool_full_disk_before_ack` | An append to the spool that fails refuses the write and fails the store |
| `an_interrupted_spool_record` | A part of a record at the end of the spool: the running store reads back the spans of its whole records only; an open of a copy of the folder, with any durability, applies nothing of the spool and empties it |
| `spool_cleanup_after_kill` | A child process is stopped with whole records in its spool. A read-only open leaves them; the next writer empties the spool and is at the last commit |
| `damaged_bytes_in_the_spool_leave_no_mark` | The store fails; no mark; the next open is the last commit |
| `a_span_read_back_is_not_priced_or_masked_again` | A replay by a store with a price table and a mask policy that the store which wrote the record did not have: the span read back is the span of the record |
| `a_failed_store_does_not_commit_on_the_timer` | See "bugs of `main`", 2 |

`tear_log` and `torn_record_does_not_hide_later_log_files` pass unchanged (`git diff 4adb084 -- crates/core/tests/model.rs`: the two functions are not in the diff). The checked length: `a_record_too_long_for_its_length_field_is_refused` holds `record_len` at `u32::MAX` and at one more, and the length of a span in a reference is made by that function. A span of 4 GiB was not made in a test.

**Bugs of `main`, found by this work.** Each was seen to fail first.

| # | What was wrong | Seen | The fix |
|---|---|---|---|
| 1 | **An append to the write log that failed did not fail the store.** A part of the record stayed in the file, the next caller's record went after it, that caller was answered, and at the next open the cut record ended its file: the answered write was gone. A caller that had passed its look at the failed state did the same | `inflight_submit_after_partial_append_is_refused` with the code of `main` put back (planted bug 14): "the caller that waited was answered with success ... after a reopen its write is gone" | D101 |
| 2 | **A store that had failed still committed on its commit timer.** After an error in `apply` a part of a batch was in the index; the timer committed it with the number of the whole record; the log file went, and the rest of the answered write with it | `a_failed_store_does_not_commit_on_the_timer`: 1 span of 3 after a reopen, before the fix | D104 |
| 3 | A span with `attributes: null` or `events: null` was `Some(null)` for the writer and `None` in its log record. No answer was wrong (the document is the same); a read-back could not be compared value for value | the model test, in the first run of the read-back check (four cases) | D102 |

Bug 1 needs an append that fails (a full disk, an I/O error); bug 2 an error in the writer thread and a commit timer. Nothing is published: no user had them.

**Planted bugs: 28, all caught on the final code.** `results/anu72-step3/plant-3a1.py` plants one bug at a time (a bug can be several edits), runs the unit tests of `wal.rs`, `tests/references.rs` and `model_small`, and puts the files back; the rows are in `results/planted-bugs-anu72-step3.jsonl` with `"step": "3a-1"`. Bugs 1 to 13 are the twelve of the design (the twelfth is two: masked again, priced again). 14 and 15 are the code of `main` for bugs 1 and 3 above, and 28 for bug 2.

**The first run caught 27 of 28, and it made the check stronger.** Bug 27 (a reference stays on a fact after its commit) was caught by no test, and bug 24 (the references of one batch in the other order) only by `tests/references.rs`, not by the model test: the check compared the span behind a reference with the span applied for that reference, not with the fact that holds the reference. Now the check ties a reference to the trace id, the span id and the start of its fact, and refuses a reference on a fact that goes into the cache. Then all 28 were planted again on the final code: the table.

| # | Bug | Caught by |
|---|---|---|
| 1 | A reference points to the record, not to the span | 13 tests of `tests/references.rs`; `model_small` |
| 2 | The checksum of a span read back is not checked | `a_span_is_read_back_by_its_reference`; 3 tests of `tests/references.rs` |
| 3 | The read uses the handle that appends (a seek on it: the next record goes to the place where the read ended) | 5 tests of `tests/references.rs`; `model_small` |
| 4 | A reference into a file that `committed` already deleted: the file of a queued tail goes with the commit before it | `a_span_is_read_back_by_its_reference`, `the_mark_and_the_spool`; `log_rotation_with_a_queued_tail`; `model_small` |
| 5 | The mark is written and not flushed (the file) | `the_mark_and_the_spool`; `a_bad_checksum_at_read_back_marks_the_store`, `a_marked_store_opens_after_the_mark_is_removed` |
| 6 | `open` looks for the mark after `Wal::open` (which then does not look itself) | `the_mark_and_the_spool`; `a_bad_checksum_at_read_back_marks_the_store` |
| 7 | A read-only open ignores the mark | `a_bad_checksum_at_read_back_marks_the_store` |
| 8 | A failed read call writes the mark | `a_span_is_read_back_by_its_reference`; `a_transient_read_failure_replays` |
| 9 | With `Durability::None` no spool is written | 9 tests of `tests/references.rs`; `model_small` |
| 10 | The spool is replayed at `open` | `the_mark_and_the_spool`; 4 tests of `tests/references.rs` |
| 11 | A second writer that is refused empties the spool (the spool is emptied before the writer lock) | `second_writer_cannot_clear_spool`; `model_small` |
| 12 | A span read back is masked again | `a_span_read_back_is_not_priced_or_masked_again` |
| 13 | The cost of a span read back is settled again | `a_span_read_back_is_not_priced_or_masked_again` |
| 14 | The code of `main`: an append that fails does not fail the store, and the next record goes into the file after the cut one | `no_record_follows_an_append_that_failed`, `the_mark_and_the_spool`; `inflight_submit_after_partial_append_is_refused`, `spool_full_disk_before_ack` |
| 15 | The code of `main`: `attributes: null` and `events: null` stay Some(null) for the writer, and the log record holds None | `model_small` |
| 16 | No second look at the failed state under the lock of the log (the failed state is set, but a caller that waited does not see it) | `no_record_follows_an_append_that_failed`, `the_mark_and_the_spool`; `inflight_submit_after_partial_append_is_refused` |
| 17 | The mark is written and its folder is not flushed | `the_mark_and_the_spool`; `a_bad_checksum_at_read_back_marks_the_store`, `a_marked_store_opens_after_the_mark_is_removed` |
| 18 | A read-only open empties the spool | `second_writer_cannot_clear_spool`, `spool_cleanup_after_kill`; `model_small` |
| 19 | A writer `open` does not empty the spool | `the_mark_and_the_spool`; `an_interrupted_spool_record` |
| 20 | A commit deletes log files while the mark is there | `the_mark_and_the_spool` |
| 21 | Damaged bytes in the spool leave the mark | `damaged_bytes_in_the_spool_leave_no_mark` |
| 22 | A reference does not count the place of its record in the file (right for the first record of a file only) | `a_span_is_read_back_by_its_reference`; 6 tests of `tests/references.rs`; `model_small` |
| 23 | The place of the next record is not set back to 0 in a new file | `a_span_is_read_back_by_its_reference`, `the_mark_and_the_spool`; 6 tests of `tests/references.rs`; `model_small` |
| 24 | The spans of a batch get the references of the batch in the other order | 5 tests of `tests/references.rs`; `model_small` |
| 25 | In a replay the place of a span does not count the header of its record | `a_record_of_spans_is_coded_span_by_span`, `a_span_is_read_back_by_its_reference`; 5 tests of `tests/references.rs`; `model_small` |
| 26 | A replayed record gets the place of the record after it | `a_span_is_read_back_by_its_reference`; 5 tests of `tests/references.rs`; `model_small` |
| 27 | The reference of a span stays on its fact after the commit (it goes into the cache) | 8 tests of `tests/references.rs`; `model_small` |
| 28 | A failed store commits on the commit timer (the code of `main`) | `a_failed_store_does_not_commit_on_the_timer` |

**All suites on the final code** (code at `92b8837`; each log read; one script ran them one after the other, while the second planted run used a copy of the checkout: nothing here is a time).

| Suite | Switches off | `MAGPIE_TESTING_CUT_TEXTS=1` | cut and `MAGPIE_TESTING_SCAN_SEARCH=1` |
|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 208 passed, 0 failed, 11 ignored (17 files) | 208, 0, 11 | 208, 0, 11 |
| `cargo test --release -p magpie-server` | 55 passed, 0 failed | 55, 0 | not run |
| S3 on MinIO (`--test s3`, `S3_TESTS=require`) | 9 of 9 | 9 of 9 | not run |
| `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks | 22 of 22 (`CUT=1`) | not run |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 | 12 of 12 (`CUT=1`) | not run |
| `bench/import/run.sh dev 256` | 8 of 8 checks, the two exports equal | 8 of 8, equal (the import store has a spool) | not run |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 0 of 710 answered writes lost | `--cut`: 0 of 694 | not run |
| `magpie-stress crash --durability os --n 20` | 0 of 952 | `--cut`: 0 of 935 | not run |
| `magpie-stress crash --durability none --n 20` | pass: after each kill the store is one whole state of the model (55 of 686 answered writes were not committed and are gone, as a store with no log says) | `--cut`: pass (71 of 741). This run does not show that the spool stays away: a spool that came back would be a later whole state. `spool_cleanup_after_kill`, `an_interrupted_spool_record` and planted bug 10 show that | not run |

Once, with the switches off: Node 273 of 273 (`npm ci && npm run build && npm test`), Python 24 of 24, `node bench/node/run.mjs dev` and `bench/python/run.py dev` (all checks `ok=true`), `cargo test --release -p magpie-bench` 11 of 11, `cargo check --workspace --all-targets` 0 warnings. The crash results: `results/anu72-step3/stress-crash-3a1-*.json`. The other logs were read and are not kept. An import with the cut switch on has the folder `spool/`, and an import with it off has none (looked at by hand on two store folders).

**What differs from the design** (version 7).

1. The tests are in `tests/references.rs`, not in `tests/pieces.rs`: they are about the log, and their switches are for one thread or one store.
2. There is no forced rebuild yet. Where the design's test text says "a forced rebuild reads it", the test uses `testing::read_back` or the check of `testing::READ_BACK` in the commit.
3. The equivalence is checked inside the store (the writer compares with the span it was given), not by the model test from outside: the commit of a replay is inside `Store::open`, where no test can stand.
4. A file that is gone, or that ends before the span, is damage too and leaves the mark (the design named the checksum and the length). The design says "wrong both times"; the rule is "wrong in one try at least, and no try read the span" (the first code wrote no mark when one try failed in the read call and the other got wrong bytes: that was wrong, finding 2 of the review).
5. A reference does not hold the record number. The mark finds it by a walk over the headers of the file; if a header on the way cannot be read, the mark says so and still names the file and the byte range.
6. The reference is behind one pointer on the fact (`SpanFact::at`): 8 bytes on every fact, 24 more for a pending one. `FACT_BYTES` did not change; a span with a reference counts 32 bytes more (`REF_BYTES`).
7. The spool holds the records of spans only: no record of a score, a `delete_trace`, a drop or a delete.
8. The rule "an append that fails fails the store" holds for every store with a log, with or without pieces: it is a bug of `main`. The log also refuses by itself (`Wal::broken`), so the writer thread's own append (the retention timer) is covered too.
9. `second_writer_cannot_clear_spool` opens the second writer in the same process (the writer lock excludes there too); `spool_cleanup_after_kill` and `repair_keeps_the_references` use a child process.
10. The counts of the read-back are their own list (`testing::READ_BACK_DONE`), not in `testing::WORK`, whose eight names are in result files.
11. A replay finds the places of the spans by a walk over the record with the plain reader of `serde_json` (the design: "`Wal::open` ... also gives the byte range of each span"). A record in another layout than `encode` writes gives its spans and no reference; no code makes one. (The first code used `RawValue` and the feature `raw_value`: finding 1 of the review.)
12. The brief of this change said "the import now writes a spool". It does only for a store that has or makes pieces, as the design says (3.2, 9).

**A flaky test, found and closed: not the engine, a limit of the writer lock that F61 names.** `tests/references.rs` failed in 3 of 80 runs, each time in another test, with "another writer has this store open" at a reopen right after a drop. A test that starts a child process gives the child, from its start to its `exec`, a copy of every open file of the test process, also of the lock file of another test's store; the lock of the operating system is held while the copy lives. 0 failures in 120 runs without the two tests that start a child; 0 in 120 after the change (a test starts its child while no other test of the file runs). (The built test file run in a loop: `for i in $(seq 80); do target/release/deps/references-*; done`, counted by exit status; the outputs are not kept.) For the product it means: a process that has stores open and starts a child process can get a writer `open` refused for a moment after a close of the same folder. `magpie-server` starts no child process. Some names in the first planted run are such failures (`a_transient_read_failure_replays` under bugs 12 and 19): one more reason for the second run.

**Limits, and what is not done.**
- **Nothing is timed.** The rules of the gate (a load more than 5% slower, an import with the spool more than 10% slower: stop) are open until `timed-3a1.sh` has run.
- "The mark is flushed" is tested by a count of the flush calls of the mark and of its folder, not by a power cut.
- The mark is a file of the local folder: a reader on S3 (`open_on`) does not see it (the design, 3.8 point 8).
- A record whose file name is not a name that this code makes gets no references (its spans cannot be read back). No code makes such a file.
- The privacy tests of the design's 12.3 for the spool (`the_bytes_are_gone_after_a_purge`, `nothing_private_reaches_the_store` with the spool as a named place) are in the list of change 3a-2. Those two tests use `Durability::Os`, so they have no spool: that they pass with the cut switch on says nothing about the spool (the first text of this section said it did). The spool has its own test since the review: `the_spool_holds_masked_text_and_is_purged`.
- One machine, macOS. Linux by the same system calls, not run. Windows not built (`read_at` has a Windows form that was not compiled).

**Decisions: D98 to D107** (D107 after the second review).

### F62, after the review of change 3a-1 (2026-12-02): four findings, all closed; the first one was also a bug of `magpie-server` on `main`

A second model reviewed `4adb084..f5c95c6` and said: do not merge. Four findings, each proved by a scratch test. Each is closed here with a test of its own that was SEEN TO FAIL before the fix (`crates/core/tests/references.rs` unless another file is named). The text of F62 above is corrected where it said a wrong rule was wanted. Code at `3f6ce9c`. No number is a time.

| # | Finding | The test, and what it showed before the fix | The fix |
|---|---|---|---|
| 1 | **An accepted span changed at recovery, in every build.** Change 3a-1 turned on the feature `raw_value` of `serde_json` (to find byte ranges at a replay). With it, `serde_json` reads an object whose first key is `$serde_json::private::RawValue` as the JSON that the value under that key holds, or fails: `{"nested": {"$serde_json::private::RawValue": "1"}}` came back from the write log as `{"nested": 1}` | `json_values_survive_recovery`: `Disk` and `Os`, with and without references; a crash copy; `get_trace`, `get_span`, the export and nine filters on attribute paths before and after. It failed before the recovery was even reached: the span was READ with `events: None` | The feature is out of `crates/core`. A replay walks a record with the plain reader of `serde_json`. And the store reads the JSON values of a span and of a filter with its own reader (`json.rs`, D105) |
| 2 | **Damage that was seen left no mark.** One try of a read-back failed in the read call, the other got wrong bytes: the result was "the read failed", no mark | `wrong_bytes_in_one_try_leave_the_mark`, both orders: no mark, and the next open had 0 of the 2 answered writes | Wrong bytes win (D99) |
| 3 | **Text of a deleted user could stay in the spool.** The cleanup of `spool/` at a writer open dropped an error | `a_spool_that_cannot_be_emptied_stops_the_open`: the open went on with the file there | The open fails and names the file, before it makes or changes anything else. A commit that cannot delete a file of the log or the spool says so (`a_log_file_that_a_commit_cannot_delete_is_reported`). D106 |
| 4 | **The read-back check could be fooled.** It tied a reference to its span by the three ids, and the span it expected moved with the reference | `twins_in_one_batch_keep_their_own_references`, with planted bug 24: three spans with the same ids, other text and cost, their references changed over: the check passed | The expected span is a part of its own item of the batch; planted bug 24 now gives READ-BACK DIFFERS |

**Finding 1 was larger than the review said: `magpie-server` had it on `main`.** `cargo tree -p magpie-server -e features -i serde_json` at `4adb084`, with the feature taken out of `crates/core`: `raw_value` is still on, asked for by `axum v0.8.9`. Cargo turns a feature on for every crate of one build. So in every build of `magpie-server`, before change 3a-1:
- a span with the key in an EVENT (an attribute of an OTLP span event) was read with no events at all, on every read: the stored events are JSON text, read again at each read (`a_reserved_json_key_is_a_plain_key` in `crates/server/tests/server.rs`: `"events":null` with the old reader);
- a span with the key in its attributes came back changed from a replay of the write log, or the store did not open (a value under the key that is not a JSON text is an error of the record);
- a JSON string of a client (`gen_ai.*` messages, a LangSmith run of an import) with the key was read as another value (`a_json_string_is_read_as_it_is`).
What change 3a-1 added was the same bug for every other build: the library, the Node and Python packages (they build `magpiedb` with the workspace features: with `raw_value` at `f5c95c6`, without it at `4adb084` and now), the bench, the stress tool. Nothing is published, and the key is one that no SDK sends by itself; a client can send it on purpose.

**The gap in the tests, and how it is closed.** The model test's generator made attribute keys from a fixed list (`KEYS`) with no such key, and one fixed events value. The crash test (`magpie-stress crash`) writes spans with no attributes and no events at all. So no test ever wrote a value that the two readers read in two ways; the comparisons themselves were sound (the reference of the model test never reads JSON). Closed in four places: (1) `model_json` (16 seeds of the model test, half with cut texts): spans with the two reserved keys of `serde_json` in their attributes and events, through commits, reopens, crash copies with a replay, read-only stores and exports loaded again; (2) the tests of `crates/core` are now BUILT with `raw_value` on (a dev-dependency), as the server is, and a unit test fails if that is ever not so; (3) every `Store::open` asks once in a process if the build reads a span back with the bytes it wrote (`json::check_build`), and no store opens if not (a build with `arbitrary_precision`, or without `float_roundtrip`); (4) the bytes of a log record are held against a text written out in a test and against the code of `main` (`a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back`). `magpie-stress crash` was not changed: it still has no attributes.

`model_json` alone, one run (`cargo test --release -p magpiedb --test model model_json -- --nocapture`): 376 spans with a reserved key in their attributes, 378 in their events, 20 crash checks (each opens a copy of the store, which applies the write log again). The test fails under 200, 200 and 6. With the old reader of a span's attributes, of its events, or of the stored events, it fails (planted bugs 30, 31, 32).

**The spool and a delete of a user** (the question of finding 3). `spool/` is a place with text of users, as `wal/` is. It holds masked text only (the record is made after the mask). A span of the user that is in the spool when `delete_traces` comes: the delete first commits everything that was accepted before it; a file of the spool goes at the commit that holds its last record; the first commit of `purge_deleted` covers every record that was appended before the purge was asked for. So after the delete and the purge, a file in `spool/` (or `wal/`) holds only writes that came after the delete. Test: `the_spool_holds_masked_text_and_is_purged` (a pending span of the user in the spool, the spool bytes read before the commit; a write of another user stays pending over the delete and the purge; then every file under the store folder is read).

**The missing tests of the review, each one:** `raw_value_attribute_survives_recovery` is `json_values_survive_recovery` (with nested event objects) and the record of `main` with the literal key in `wal.rs`; `a_read_error_then_bad_bytes_must_mark` is `wrong_bytes_in_one_try_leave_the_mark` (both orders, the mark flushed, writer and read-only opens refused, the second record whole); `failed_spool_cleanup_must_not_succeed` is `a_spool_that_cannot_be_emptied_stops_the_open`, and the unlink that fails at a commit is `a_log_file_that_a_commit_cannot_delete_is_reported` (reported: the commit fails with the name of the file, and the next open removes it); `swapped_same_identity_refs_are_rejected` is `twins_in_one_batch_keep_their_own_references` with planted bug 24; `none_spool_is_masked_and_purged` is `the_spool_holds_masked_text_and_is_purged`.

**Planted bugs after the review: 38, all caught.** The 28 of before on the new code, and 10 of the review (29 to 38: each finding as the code before its fix, and more). `results/planted-bugs-anu72-step3.jsonl`, the rows with `"step": "3a-1, after the review"`.

Bugs 1 to 28: as in the table above, all caught again (24 now also by the twins test and by `model_json`). The ten of the review:

| # | Bug | Caught by |
|---|---|---|
| 29 | Finding 1, the code of `main`: the attributes of a span are read with the reader of `serde_json::Value` (the check of the build at `open` is on: it refuses every store) | `this_build_reads_back_what_it_writes`, `a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back`; 21 tests of `tests/references.rs`; `model_small`; `model_json` |
| 30 | Finding 1, the code of `main`: the attributes of a span are read with the reader of `serde_json::Value`, and no open checks the build | `this_build_reads_back_what_it_writes`, `a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back`; `json_values_survive_recovery`; `model_json` |
| 31 | Finding 1, the code of `main`: the events of a span are read with the reader of `serde_json::Value`, and no open checks the build | `this_build_reads_back_what_it_writes`, `a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back`; `json_values_survive_recovery`; `model_json` |
| 32 | Finding 1, the code of `main`: the stored events of a span are read with the reader of `serde_json::Value` at every read | `json_values_survive_recovery`; `model_json` |
| 33 | Finding 1: the values of a filter on attributes, in its list form, are read with the reader of `serde_json::Value` | `a_key_is_a_key` |
| 34 | Finding 1: a replay with references reads only the first span of a record | 3 tests of `wal.rs, json.rs`; 4 tests of `tests/references.rs`; `model_small`; `model_json` |
| 35 | Finding 1: in a replay the checksum of a span is of its bytes and of all the bytes after it in the record | 3 tests of `wal.rs, json.rs`; 5 tests of `tests/references.rs`; `model_small`; `model_json` |
| 36 | Finding 2, the code before: a read call that fails in one try hides the wrong bytes of the other try (no mark) | `a_span_is_read_back_by_its_reference`; `wrong_bytes_in_one_try_leave_the_mark` |
| 37 | Finding 3, the code before: a writer open goes on when it cannot empty the spool | `a_spool_that_cannot_be_emptied_stops_the_open` |
| 38 | Finding 3: a commit drops the error of a log file that it cannot delete | `a_log_file_that_a_commit_cannot_delete_is_reported` |

**All suites after the review** (each log read; one script, while the planted bugs ran in two copies of the checkout).

| Suite | Switches off | `MAGPIE_TESTING_CUT_TEXTS=1` | cut and `MAGPIE_TESTING_SCAN_SEARCH=1` |
|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 219 passed, 0 failed, 11 ignored (17 files) | 219, 0, 11 | 219, 0, 11 |
| `cargo test --release -p magpie-server` | 57 passed, 0 failed | 57, 0 | not run |
| S3 on MinIO (`--test s3`, `S3_TESTS=require`) | 9 of 9 | 9 of 9 | not run |
| `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks | 22 of 22 (`CUT=1`) | not run |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 | 12 of 12 (`CUT=1`) | not run |
| `bench/import/run.sh dev 256` | 8 of 8 checks, the two exports equal | 8 of 8, equal | not run |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 0 of 239 answered writes lost | `--cut`: 0 of 265 | not run |
| `magpie-stress crash --durability os --n 20` | 0 of 400 | `--cut`: 0 of 320 | not run |
| `magpie-stress crash --durability none --n 20` | pass (53 of 515 answered writes were not committed and are gone, as a store with no log says) | `--cut`: pass (93 of 592) | not run |

Once, with the switches off: Node 273 of 273, Python 24 of 24 (both read the shared query examples, which have the list form of an attribute filter and its error text), `node bench/node/run.mjs dev` and `bench/python/run.py dev` (all checks `ok=true`), `cargo test --release -p magpie-bench` 11 of 11, `cargo check --workspace --all-targets` 0 warnings. The core suite is 219 where it was 208: six more tests in `tests/references.rs`, `model_json`, three unit tests of `json.rs`, one of `wal.rs`. The server is 57 where it was 55. The crash runs made fewer writes than the runs before the review (three jobs ran on the machine); the results: `results/anu72-step3/stress-crash-3a1r-*.json`. The read-back counts of the model test, one run each: `model_small` 1,177 (Os), 136 (Disk), 1,221 (spool), 103 (replay), 1,806 (oversized batch); `model_cut` 988, 72, 1,207, 65, 1,451.

**What was decided against the letter of the brief of the fix, and why.**
- "Wrong bytes in ANY try leave the mark": a second try that READS the span gives the span, also when the first try got wrong bytes. The retry of the design is for that case, and the span is there. Wrong bytes win over a failed call, in both orders.
- "Take the feature out" was not enough for `magpie-server` (axum), so the store also reads its values with its own reader.

**Not done, limits.** Nothing timed. `open_on` does not look for the mark (a local folder too: it opens a commit, not a store folder). A real power cut and a real full disk were not made. `magpie-stress crash` has no attributes. (The first text of this part said that a body of `/v1/scores` with the reserved key is refused. That was false: the server read the body into `Value`s first, and a score whose value was the object `{"$serde_json::private::RawValue":"0.5"}` was stored as 0.5. Closed after the second review, below.) With `arbitrary_precision` on in a build no store opens (by `check_build`; not run: the workspace does not build with it). One machine, macOS.

### F62, after the second review of change 3a-1 (2026-12-02): the reserved key at three more ways in, a depth rule, and a crash test that writes JSON values

The second review of `f5c95c6..a665178` found findings 2, 3 and 4 of the first review closed, the new reader of JSON equal to `serde_json` without the feature on 18,051 inputs, and a store of `main` read back to the same export bytes. It still said: do not merge. Each point is closed here with a test that was SEEN TO FAIL before the fix. Code at `37bdc5e`. No number is a time.

| # | Point | The test, and what it showed before the fix | The fix |
|---|---|---|---|
| 1 | The LangSmith import read the JSON TEXT columns of a run (`inputs`, `outputs`, `extra`, `events`, `feedback_stats`) with the reader of `serde_json::Value` | `the_json_text_of_a_run_is_read_as_it_is` (`crates/server/src/import/langsmith.rs`): the events of the run were lost (the text could not be read); the reviewer's case gave `[1]` for `[{"$serde_json::private::RawValue":"1"}]` | The plain reader of the engine (`internals::plain_json`) |
| 2 | The Node package read the spans of a `write` into `serde_json::Value` first; in a build with `raw_value` on (a build of the whole workspace) the attributes changed before the engine saw them | `the_items_of_a_package_call_are_read_straight_into_spans` (`crates/core/src/json.rs`; the tests of the engine are built with `raw_value` on), on the code of the Node package moved into the engine unchanged: the whole call was refused ("expected raw value"), or `{"nested":1}` for the reviewer's case | One reader for both packages, in the engine: `internals::items`, straight into the values. A span object with one key two times is now refused by the Node package too (the Python package did that already) |
| 3 | `/v1/scores` read its body into `Value`s first: `{"value": {"$serde_json::private::RawValue":"0.5"}}` was stored as the score 0.5 | `a_score_whose_value_is_an_object_is_refused` (`crates/server/tests/server.rs`): 200, `{"written":1}` | The scores of the body are read with the plain reader (`internals::plain_value`); the object then fails the typed read: 400 |
| 5 | A span can be accepted that the write log cannot read back (also on `main`) | `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` (`tests/references.rs`): a span with attributes 125 levels deep was accepted, and the store after a crash: "record 2 is whole but cannot be read (recursion limit exceeded)" | The depth rule, D107 |
| 5b | Found on the way, the same on `main`: a delete by a filter 126 levels deep (`not` in `not`) | `a_delete_filter_nested_too_deep_is_refused_before_the_log` (a child process stops between the two commits of the delete): the store did not open, "record 2 is whole but cannot be read (recursion limit exceeded)" | The same rule for the JSON of a delete, before its record |
| 6 | `magpie-stress crash` wrote no attributes and no events | With the old reader of attributes put back and the new values: "reopen with writer failed after kill -9 ... record 85 is whole but cannot be read" at the first kill. Before this change the same reader passed the crash test | `with_json` in `stress/src/main.rs`; the tool is built with `raw_value` on |
| 7 | Tests that were missing | `wrong_bytes_then_a_good_read_give_the_span` (the span, no mark, the retry counted); `tests/build_check.rs` (a build with an incompatible feature opens no store) | Tests only: the code was right. The comment of `read_span` that said "two times" is corrected |

**The depth rule (D107).** `attributes` and `events` of a span that comes in: at most 64 levels (`MAX_JSON_DEPTH`; a list or an object is one level). A deeper span is refused in `Store::add`, before the log record, with `InvalidSpan` that names the field and the limit; so the library, both packages, the server (400) and an import (a refused line) have it. Tests: 64 levels are stored and come back after a commit and a reopen for `Disk`, `Os` and `None`, and after a crash copy for `Disk` and `Os` (the test makes no crash copy for `None` on purpose: a store with no log gives no word for what was not committed; corrected after the third review), with pieces off and on; 65 are refused and the log does not grow; a record with a span 100 levels deep, written into a log file by hand as an older build wrote it, is applied again with pieces off and on (`a_record_of_an_older_build_with_a_deeper_value_still_replays`: the replay does not ask the rule). The shared examples have two cases (Node, Python, the server's runner). Through OTLP the rule cannot be reached: the readers of an OTLP body stop a deeper value first, with 400 (protobuf at 100 levels of its own, where a list in a list is two; test `a_value_nested_too_deep_gets_400`). A score has nothing that nests.

**The build check, in a real build.** `cargo test --release -p magpiedb --features serde_json/arbitrary_precision --test build_check`: in that build the check says no (the number `1.0E+2` is written again as `1.0e+2`, not `100.0`), and a writer open, a read-only open and an open on two folders are refused with the error that names the cause; the writer open made no folder. In the build of every other test the same file opens a store.

**Every parse of JSON from outside in the workspace** (the search: `from_str::<Value>`, `from_slice::<Value>`, `from_reader`, `from_value`, a field that is a `Value` or holds one, `serde(flatten)`, `serde(untagged)`, `serde(tag`; in `crates/`, `bindings/`, `bench/`, `stress/`). Does a buffer of serde (`flatten`, an untagged enum) make the reserved key special? Not by itself: the buffer keeps keys as they are. It is the reader of `serde_json::Value` that does, whoever calls it, also from such a buffer and from `from_value`.

| Where | What | State |
|---|---|---|
| `crates/core` `Span::attributes`, `Span::events`; the values of `Filter::attributes` (object and list form); the stored events at each read | the write log, the export, every typed read of a span | safe: the engine's own reader (first review) |
| `crates/core` `DeleteTraces` and the query types | a delete, every query | safe, and NOT because they hold no free JSON: a filter holds free JSON values in `attributes` (the row above), and those fields have the engine's own reader. The rest of these types is texts, numbers and lists of texts. (Corrected after the third review: the first text said that these types hold no free JSON value.) |
| `crates/core` every other typed read (`Score`, the mask policy, the price table, the commit payload, the commit record, a cursor) | | safe: no free JSON value in them (texts, numbers, lists of texts) |
| `crates/core` `Num`, `GroupKey` (`serde(untagged)`) | answers | safe: they are written, never read |
| `crates/core` `disk.rs` `raw` | a tool behind an ignored test that counts the bytes of a data file | safe: it reads the lengths of two fixed fields of bench data; not a way into a store |
| `crates/server` `/v1/scores` | the body of a request | FIXED (point 3) |
| `crates/server` every other route (`parse::<T>`), `/v1/traces/delete` | typed query types | safe: typed, and a filter's values go through the engine's reader |
| `crates/server` OTLP over HTTP (JSON and protobuf) and gRPC; an OTLP import line | `ExportTraceServiceRequest` | safe: typed OTLP values, no `serde_json::Value` |
| `crates/server` `genai.rs` `parse_json` (a JSON string in an OTLP attribute) | | fixed by the first review; now also a planted bug (41) |
| `crates/server` `import.rs`: the LangSmith line, the look for `resourceSpans`, the reason of a bad line | | fixed by the first review; a test and a planted bug now (`a_langsmith_run_with_a_reserved_key`, 40) |
| `crates/server` `import/langsmith.rs` `value` | the JSON text columns of a run | FIXED (point 1) |
| `crates/server` Magpie import lines, the key file, the price table, the mask policy | typed | safe |
| `crates/s3` `writer.rs`, `reader.rs` | `meta.json` of Tantivy, the commit payload, the cache note | safe: files that the store itself wrote, with fixed keys |
| `crates/s3` `lib.rs` `manifest` (`serde_json::from_slice::<Manifest>`) | the manifest of a commit in the bucket | safe: a typed read, no free JSON value in `Manifest` (added after the third review) |
| `bindings/node` `items` | the spans and scores of `write`, `upsert`, `writeScores` | FIXED (point 2) |
| `bindings/python` `items` | the same; its reader of `Value` only looked for the item of a read that had already failed | now the same function of the engine as Node |
| `bindings/node`, `bindings/python` every other call (`parse::<T>`) | typed query types, the options | safe |
| `bench/magpie` `main.rs` `InExtra` (`flatten`, `attributes: Option<Value>`, read through `Value`) | the lines of `extra.ndjson` | NOT changed: safe only because the file comes from the repo's own generator with fixed keys. A bench tool, no way into a product store; in a build with `raw_value` a reserved key there would change a benchmark input |
| `bench/magpie` `repeats.rs` (the reader of the span file, about line 200) | a span file that is named on the command line, each line read into a `Value` | NOT changed, an exception as `InExtra` (added after the third review): a bench tool that measures a data file, no way into a product store. In a build with `raw_value` a reserved key in the attributes of a line changes what the tool reads, and a number under that key stops the tool ("expected raw value": the reviewer showed both at this reader) |
| `bench/magpie` `pieces.rs` `forks_main` (`pieces-forks`, about line 1979) | a span file that is named on the command line; the tool copies the read `Value` into the fork rows that it writes | NOT changed, an exception as `InExtra` (added after the third review): in a build with `raw_value` the attributes of a fork row with a reserved key are not the attributes of the line (shown by the reviewer at this reader; the whole tool was not run with such a line) |
| `bench/*` and `stress` other reads of `Value` | their own result files, truth files, lines of their child processes, values written in the code | safe: fixed keys of their own files |

**Not done, limits.** Nothing timed. `bench/magpie` keeps its reader (the row above). The depth rule is for spans and deletes that come in; a query with a very deep filter is not limited (it is not stored). (Changed after the third review, below: one rule for every filter, of a query too.) The crash test ran in a build with `raw_value` on only. `a_span_nested…` does not make a span of 4 GiB. One machine, macOS.

**Planted bugs after the second review: 50, all caught.** The 38 of before on the new code, and 12 of the second review (39 to 50). `results/planted-bugs-anu72-step3.jsonl`, the rows with `"step": "3a-1, after the second review"`.

Bugs 1 to 38: as in the tables above, all caught again. The twelve of the second review:

| # | Bug | Caught by |
|---|---|---|
| 39 | Second review 1, the code before: the JSON text columns of a LangSmith run are read with the reader of `serde_json::Value` | `the_json_text_of_a_run_is_read_as_it_is` |
| 40 | The code of `main`: a line of a LangSmith import is read with the reader of `serde_json::Value` | `a_langsmith_run_with_a_reserved_key` |
| 41 | The code of `main`: a JSON string of an OTLP attribute is read with the reader of `serde_json::Value` | `a_json_string_is_read_as_it_is` |
| 42 | Second review 3, the code before: the body of /v1/scores is read into `serde_json::Value` | `a_score_whose_value_is_an_object_is_refused` |
| 43 | Second review 2, the code of the Node package before: the spans of a `write` are read into `serde_json::Value` first | `the_items_of_a_package_call_are_read_straight_into_spans` |
| 44 | Second review 5: the depth rule lets 65 levels in | `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` |
| 45 | Second review 5: the depth rule is asked when a record of the write log is applied again (a record of an older build stops the open) | `a_record_of_an_older_build_with_a_deeper_value_still_replays` |
| 46 | Second review 5, the code of `main`: `Store::add` does not ask the depth rule | `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` |
| 47 | Second review 5: the depth rule does not look at `events` | `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` |
| 48 | Second review 5, the code of `main`: a delete by a filter of any depth goes into the log | `a_delete_filter_nested_too_deep_is_refused_before_the_log` |
| 49 | Second review 5: the depth of a value does not count what is inside an object | `the_depth_of_a_value` |
| 50 | Second review 7: wrong bytes in the first try leave the mark though the second try read the span | `a_span_is_read_back_by_its_reference`; `wrong_bytes_then_a_good_read_give_the_span` |

**All suites after the second review** (each log read; one script, while the planted bugs ran in two copies of the checkout).

| Suite | Switches off | `MAGPIE_TESTING_CUT_TEXTS=1` | cut and `MAGPIE_TESTING_SCAN_SEARCH=1` |
|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 227 passed, 0 failed, 11 ignored (18 files) | 227, 0, 11 | 227, 0, 11 |
| `cargo test --release -p magpie-server` | 61 passed, 0 failed | 61, 0 | not run |
| S3 on MinIO (`--test s3`, `S3_TESTS=require`) | 9 of 9 | 9 of 9 | not run |
| `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks | 22 of 22 (`CUT=1`) | not run |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 | 12 of 12 (`CUT=1`) | not run |
| `bench/import/run.sh dev 256` | 8 of 8 checks, the two exports equal | 8 of 8, equal | not run |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 0 of 499 answered writes lost; 3,043 spans written with attributes and a reserved key, 2,023 with events | `--cut`: 0 of 248; 1,600 and 1,068 | not run |
| `magpie-stress crash --durability os --n 20` | 0 of 261; 1,644 and 1,097 | `--cut`: 0 of 323; 2,008 and 1,341 | not run |
| `magpie-stress crash --durability none --n 20` | pass (99 of 676 answered writes were not committed and are gone, as a store with no log says); 3,425 and 2,275 | `--cut`: pass (41 of 471); 2,592 and 1,729 | not run |

Once, with the switches off: Node 275 of 275 (273 before: the two new shared examples), Python 24 of 24, `node bench/node/run.mjs dev` and `bench/python/run.py dev` (all checks `ok=true`), `cargo test --release -p magpie-bench` 11 of 11, `cargo check --workspace --all-targets` 0 warnings, and the build check in a build with `serde_json/arbitrary_precision` (1 of 1: every open refused). The core suite is 227 where it was 219 (five tests more in `tests/references.rs`, `tests/build_check.rs`, two unit tests of `json.rs`); the server 61 where it was 57. The crash results: `results/anu72-step3/stress-crash-3a1s-*.json` (each says `build_reads_the_key_its_own_way: true`). The read-back counts of the model test, one run each: `model_small` 1,239 (Os), 135 (Disk), 1,231 (spool), 138 (replay), 1,842 (oversized batch); `model_cut` 1,007, 72, 1,198, 70, 1,453; `model_json` 376 spans with a reserved key in their attributes, 378 in their events, 20 crash checks. After these runs two assertions were added to two tests (a key two times in a span of a package call is refused; 65 lists in an OTLP/JSON body are a 400), and the unit tests of the engine (68) and `crates/server/tests/server.rs` (8) were run again.

**Decisions: D105 (the rule for JSON from outside, with its helpers), D107 (the depth rule).**

### F62, after the third review of change 3a-1 (2026-12-02): one depth rule for every filter and every JSON value, counted on the value

(Read with the part after the fourth review: the limit of a filter in this part, 64 levels, is now 32, and the reader of 200 levels of this part is out.)

The third review of `a665178..0b120ef` found the three ways in of the second review closed and no accepted write that changes. It said: do not merge, for one P2 and two P3. Each point is closed here; each test was SEEN TO FAIL before the fix. Code at `87bdb4b`. No number is a time.

**P2: a very deep value that Rust code builds stopped the process** (a stack overflow; the same on `a665178` and on `main`). Three places: a delete made the JSON of its filter BEFORE it counted the levels; `Store::add` found a span that was too deep and then let it go with a drop that calls itself for each level; a query had no limit and its build calls itself. A JSON text from outside could not do this: the readers of JSON stop at 128 levels.

**The rule now (D107), the same words in the READMEs, the type files and the error texts:**

> At most 64 levels. In `attributes` and `events` of a span, a list or an object is one level, and what is in it is one level deeper. In a filter, of a query or of a delete, each `and`, `or`, `not` and each span condition of a trace filter (`root`, `anySpan`) is one level deeper than the filter it is in, and a list or an object in a value of `attributes` counts on from there. A deeper span or filter is refused.

How it is asked: the levels are counted on the typed value with a work list (`query::check_levels`, `json::deeper_than`), before anything that calls itself for each level touches the value (a clone, a serializer, the build of a query, a drop). One function counts the filter of every query (`search`, `search_query`, `count`, `aggregate`, `aggregate_query`, `find_traces`, `aggregate_scores`, `export`) and of a delete, so the two cannot differ. A span that the store took over and refuses is taken apart level by level (`json::drop_flat`), so the error reaches the caller. A value that the caller keeps is still dropped by the caller, and that drop calls itself: it is theirs (said in the Rust docs of `MAX_JSON_DEPTH`).

| Test (`crates/core/tests/depth.rs`; each deep call runs on a thread with a stack of 192 KB) | What it showed before the fix |
|---|---|
| `a_delete_by_a_very_deep_filter_is_an_error` (20,000 `not`) | the test process stopped: a stack overflow |
| `a_query_with_a_very_deep_filter_is_an_error` (20,000 `not`) | the test process stopped: a stack overflow |
| `every_query_type_asks_the_depth_of_its_filter` (each call that takes a filter) | the test process stopped: a stack overflow |
| `a_write_of_a_very_deep_span_is_an_error` (200,000 lists in each other, in `attributes` and in `events`, `write` and `upsert`) | the test process stopped: a stack overflow |
| `a_very_deep_value_in_an_attribute_filter_is_an_error` (200,000 lists, in a query and in a delete) | the test process stopped: a stack overflow |
| `a_filter_of_64_levels_is_taken_and_65_are_refused` (`not`, `and`, `or`, `anySpan`; a query and a delete) | "count, 65 `not`: taken": a query had no limit. A delete took 61 `not` or 30 `and` and refused 62 or 31 (the reviewer's numbers; the count was on the JSON) |
| `a_delete_of_64_levels_is_applied_again_after_a_crash` (a child process stops between the two commits of a delete by 64 levels of `and`) | first "the delete was not finished by the open" (the old count refused 64 `and`); then, with the new count: "record 2 is whole but cannot be read (recursion limit exceeded at line 1 column 19905)" |
| `the_reader_of_json_stops_a_deeper_text_by_itself` | passed before too: it holds what was already true (a text deeper than the reader reads gets the error of the reader, in a package call, a query and a delete) |
| `a_record_deeper_than_the_reader_goes_is_read` (`wal.rs`) | written with the new read of the log (below); it fails with that read off (planted bug 60) |
| `a_filter_nested_too_deep_gets_400` (`crates/server/tests/server.rs`), two cases in `testdata/query-examples.json` | written after the fix; seen to fail as planted bug 61 (the count of `count` and `find_traces` taken out): the run of the shared examples failed (`query_examples`), and `a_filter_nested_too_deep_gets_400`, run by hand with the same edits: "/v1/count: {"count":0}", 200 where 400 is expected |

**A thing that the rule made necessary: the write log reads a record deeper than 128 levels.** (TAKEN OUT after the fourth review, below: this reader was not asked for, and it was unsafe. The limit of a filter is now 32 levels, and the log reads with the reader of `serde_json` only.) The rule counts 64 levels on the filter. A delete by a filter of 64 levels of `and` is then a log record of 132 levels of JSON (an `and` is a list and an object), and the reader of JSON stops at 128: the store took the delete and could not apply it again after a crash (the test `a_delete_of_64_levels_is_applied_again_after_a_crash`, above). Two ways out: refuse such a filter for a delete only (then a query and a delete differ, against the decision), or read the record. Done: `wal::whole` reads a whole record that the reader refuses for its depth again with the limit of the reader off, when a pass over its bytes says that it is not deeper than 200 levels (`DEEPEST_RECORD`). For that `crates/core` asks for the feature `unbounded_depth` of `serde_json`. Its source was read: it adds the one method `disable_recursion_limit` and changes no read that does not call it (the rule "no feature of `serde_json` in the engine" is now "no feature that changes how JSON is read"; D105).

**P3 (a): a store of a build from before the rule.** What was measured. The reviewer, on the code of `a665178`: a store with spans of 65 to 122 levels in `attributes` opens after a crash and exports as before (the same 40,356 export bytes with pieces off and on); `magpie-server import --format magpie` of that export into a new store refuses each of those lines (exit 1, `skippedLines: 58`, `spansInStore: 0`). That is the rule: an import is a write, and a write of more than 64 levels is refused. Here (`wal.rs`, `a_record_deeper_than_the_reader_goes_is_read`): the reader of a span line stops above 126 levels, so 126 is the deepest that came in as JSON (a package call, a request, an import line); the reader reads a log record with such a span by itself up to 123 levels, and `wal::whole` reads it up to 196. So a store of an older build with a span of 124 to 126 levels, which did not open after a crash ("recursion limit exceeded"; test `a_record_of_an_older_build_with_a_deeper_value_still_replays`, planted bug 60), opens now. The replay does not ask the rule, so every such store opens, answers and exports as before; only the import of its export skips those lines, and counts and names them. Nobody has such a store: nothing is published. The server README says this in its part on bad lines of an import. Not measured: a span deeper than 126 levels that Rust code gave to an older build.

**P3 (b): what the 64-level test covers.** `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` reads the 64-level span back after a commit and a reopen for `Disk`, `Os` and `None`, and after a crash copy for `Disk` and `Os` only. For `None` it makes no crash copy on purpose: a store with no log gives no word for what was not committed. The text above said "after a crash copy and after a reopen, for `Disk`, `Os` and `None`": corrected there.

**P3 (c): the crash test.** `magpie-stress crash` compares every field of every span while the store has fewer than 6,000 traces; above that it compares the spans of a sample of the traces (`verify(.., 3000)`). The runs of 20 kills here stay far under 6,000. `stress/AGENTS.md` said "every span": it now says "sampled above 6,000".

**P3: the table of JSON reads** (above) has three rows more and one row corrected: the two bench readers that read a span file through `Value` (`bench/magpie/src/repeats.rs`, `bench/magpie/src/pieces.rs` `pieces-forks`), listed as exceptions next to `InExtra` and not changed; the typed `Manifest` read of `crates/s3`; and `DeleteTraces` and the query types, which DO hold free JSON (the values of an attribute filter) and are safe because those fields have the engine's own reader.

**Planted bugs after the third review (the script now has 61).** 17 planted in this round, all caught: the six of the second review that touch the depth rule (44 to 49, on the new code) and eleven new ones (51 to 61). Bugs 1 to 43 and 50 were not planted again. `results/planted-bugs-anu72-step3.jsonl`, the rows with `"step": "3a-1, after the third review"`. Where a row says that the run stopped with a stack overflow, the test process ended with a signal: a call went deeper than the small stack of the test, which is the bug; the other tests of that file did not run then.

| # | Bug | Caught by |
|---|---|---|
| 44 | Second review 5: the depth rule lets 65 levels in | `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log` |
| 45 | Second review 5: the depth rule is asked when a record of the write log is applied again (a record of an older build stops the open) | `a_record_of_an_older_build_with_a_deeper_value_still_replays` |
| 46 | Second review 5, the code of `main`: `Store::add` does not ask the depth rule | `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, the run of `tests/depth.rs` stopped: a stack overflow |
| 47 | Second review 5: the depth rule does not look at `events` | `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, `the_reader_of_json_stops_a_deeper_text_by_itself` |
| 48 | Second review 5, the code of `main`: a delete by a filter of any depth goes into the log | `a_delete_filter_nested_too_deep_is_refused_before_the_log`, the run of `tests/depth.rs` stopped: a stack overflow |
| 49 | Second review 5: the depth of a value does not count what is inside an object | `the_depth_of_a_value` |
| 51 | Third review, the code before: the depth of a delete is counted after the delete was made into JSON (a step that calls itself for each level) | the run of `tests/depth.rs` stopped: a stack overflow |
| 52 | Third review, the code before: the levels of a delete are counted on its JSON, where an `and` is two levels and the envelope three more | the run of `tests/depth.rs` stopped: a stack overflow |
| 53 | Third review, the code of `main`: the filter of a query is not asked (`count`) | the run of `tests/depth.rs` stopped: a stack overflow |
| 54 | Third review: `search` copies the filter (a step that calls itself) before the depth is asked | the run of `tests/depth.rs` stopped: a stack overflow |
| 55 | Third review: the span conditions of a trace query itself (`root`, `any_span`) are not counted | `a_filter_of_64_levels_is_taken_and_65_are_refused` |
| 56 | Third review: a span condition of a trace filter is no level | `a_filter_of_64_levels_is_taken_and_65_are_refused` |
| 57 | Third review: a value of an attribute condition is not counted | the run of `tests/depth.rs` stopped: a stack overflow |
| 58 | Third review: the count of the levels of a filter starts at 1 (64 levels are refused) | `a_delete_of_64_levels_is_applied_again_after_a_crash`, `a_filter_of_64_levels_is_taken_and_65_are_refused` |
| 59 | Third review, the code before: a span that the store refuses for its depth is dropped as it is (its drop calls itself for each level) | the run of `tests/depth.rs` stopped: a stack overflow |
| 60 | Third review: the write log does not read a record that is deeper than the reader of JSON goes by itself (the code before) | `a_record_deeper_than_the_reader_goes_is_read`, `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_delete_of_64_levels_is_applied_again_after_a_crash` |
| 61 | Third review, the code before: the filter of a query is not counted (`count`, `find_traces`): the server answers a filter of 65 levels | `query_examples`; by hand with the same edits: `a_filter_nested_too_deep_gets_400` (cargo stops at the first test file that fails) |

**Suites after the third review** (each log read; one script, while the planted bugs ran in copies of the checkout; nothing timed).

| Suite | Switches off | `MAGPIE_TESTING_CUT_TEXTS=1` | cut and `MAGPIE_TESTING_SCAN_SEARCH=1` |
|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 237 passed, 0 failed, 11 ignored (19 files) | 237, 0, 11 | 237, 0, 11 |
| `cargo test --release -p magpie-server` | 62 passed, 0 failed (9 of them are the S3 tests, which skip themselves with no MinIO) | not run | not run |
| Node (`npm ci && npm run build && npm test`) | 277 of 277 | not run | not run |
| Python (`unittest discover`) | 24 of 24 | not run | not run |
| `cargo check --workspace --all-targets` | 0 warnings, before and after the suites | | |
| `tests/build_check.rs` with `--features serde_json/arbitrary_precision` | 1 of 1 (every open refused) | | |
| `node bench/node/run.mjs dev`, `bench/python/run.py dev` | 9 of 9 checks `ok=true`, each | not run | not run |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 0 of 754 answered writes lost; 4,517 spans written with attributes and a reserved key, 3,014 with events | not run | not run |
| `magpie-stress crash --durability os --n 20` | 0 of 1,045; 6,236 and 4,153 | not run | not run |
| `magpie-stress crash --durability none --n 20` | pass (84 of 765 answered writes were not committed and are gone, as a store with no log says); 3,980 and 2,654 | not run | not run |

The core suite is 237 where it was 227: the nine tests of `tests/depth.rs` and one unit test of `wal.rs`. The server is 62 where it was 61 (`a_filter_nested_too_deep_gets_400`). Node is 277 where it was 275: the two new shared examples (a `count` with 65 `not`; a `findTraces` with 64 `not` in an `anySpan`). The crash results: `results/anu72-step3/stress-crash-3a1t-off-*.json` (558, 686 and 485 traces at the end, far under the 6,000 where the compare of spans becomes a sample). All of this ran on `87bdb4b`. After it, the unit test `a_record_deeper_than_the_reader_goes_is_read` got the depths of a span record of an older build (123, 124, 126, 196, 197) and two comments were corrected; then the unit tests of `wal.rs` (9 of 9), `tests/references.rs` (28 of 28), `tests/depth.rs` (9 of 9) and `cargo check --workspace --all-targets` (0 warnings) were run again.

**Not done, limits.** Nothing timed. The suites that this round's code does not touch were not run again: S3 on MinIO, `bench/magpie/run.sh`, `bench/import/run.sh`, `cargo test -p magpie-bench`, the server suite with the cut switch, the crash test with `--cut`. Planted bugs 1 to 43 and 50 were not planted again (44 to 49 and 51 to 61 were). The two bench readers keep the reader of `Value`. A value that the caller keeps and that is deeper than its stack still stops the process at the caller's own drop. The limit of `wal::whole` (200 levels) is a chosen number; the open of a store with a record that deep was not run on a thread with a small stack. One machine, macOS.

**Decisions: D107 (rewritten: one rule, counted on the value), D105 (the note on `unbounded_depth`).**

### F62, after the fourth review of change 3a-1 (2026-12-02): the reader of 200 levels is out; a filter has at most 32 levels; no log record is deeper than 100 levels

The fourth review of `0b120ef..c9188ad` found the faults of the third round closed (the aborts of a write, a delete and a query; the count at the edges; all 253 shared API answers the same). It said: do not merge, for three faults, all PROVED. Their one cause is a thing that the third round built without a request: **a reader in the write log that read a record of up to 200 levels**, made so that a delete by a filter of 64 levels (a record of 133 levels) could be read back. That reader was built, reviewed, found unsafe, and is taken out. The two proofs of the review:

- **It stopped the process at `open`.** A whole record with 197 `not` in each other (200 levels of JSON, a good checksum) overflowed the stack at `open` on a thread with 1 MiB in a release build and 3 MiB in a debug build; the code before returned a read error on the same stacks. The pass over the bytes bounded the nesting, not the stack, and it ran after a first parse that calls itself.
- **It let data through that another reader then dropped without a word.** A record with a span whose `events` have 128 levels now opened, and the span came back with NO events, in `get_trace`, in the export and after a reopen: the reader of the stored events has the limit of 128 and turned its error into "no events". Before: an error of the open.

The third fault was next to it: `write` and `upsert` on a READ-ONLY store answered `ReadOnly` before the depth check, and the drop of the span that they had taken over stopped the process (200,000 lists; on `main` too).

Code at `0787b20`. No number is a time.

**The rule now (D107), the same words in the READMEs, the type files and `crates/core/AGENTS.md`:**

> A span has at most 64 levels, a filter at most 32. In `attributes` and `events` of a span, a list or an object is one level, and what is in it is one level deeper. In a filter, of a query or of a delete, each `and`, `or`, `not` and each span condition of a trace filter (`root`, `anySpan`) is one level deeper than the filter it is in, and a list or an object in a value of `attributes` counts on from there. A deeper span or filter is refused.

**What was done.**

1. The reader of 200 levels and the feature `unbounded_depth` are out. The write log reads a record with the reader of `serde_json` only, as on `main`; `crates/core/Cargo.toml` is the file of `0b120ef` again.
2. A filter has at most 32 levels (`MAX_FILTER_DEPTH`), in a query and in a delete, counted as before. A span keeps 64.
3. The bound is proved by measure (below).
4. `open` reads the records of the log on a thread of its own with a stack of 16 MiB (D108, below).
5. `write`, `upsert` and `delete_traces` ask the depth rule FIRST, before every other reason to return; the calls of a query did already.
6. A stored text of events that cannot be read is an error that names the span, not a span with no events (D109).

**Each test, and what it showed on the code before** (`c9188ad`, in a copy of the checkout with the new test file; the constant that the file names was added there with the old value).

| Test | What it showed before the fix |
|---|---|
| `a_filter_of_32_levels_is_taken_and_33_are_refused` (`tests/depth.rs`; `not`, `and`, `or`, `anySpan`, `root`, a mix, a value of an attribute condition; a query and a delete) | the limits were (64, 64): 33 levels were taken |
| `the_depth_rule_comes_before_every_other_return` (a span of 200,000 lists and a filter of 20,000 levels, on a thread with 192 KiB, for a store that writes, a read-only store and a store that has failed; with a span and a filter that are also invalid in another way) | a store that writes: every call returned its error. A read-only store: the test process stopped, a stack overflow (release) |
| `the_deepest_record_of_each_kind_is_applied_again_after_a_crash` | "a record of Delete is 132 levels deep" (release and debug) |
| `a_record_deeper_than_the_reader_goes_stops_the_open_with_an_error` (the two records of the review, and 128, 200, 300, 5,000 and 200,000 levels as events, as `not` and as `and`; pieces off and on; the open on a thread with 1 MiB) | the test process stopped at the first record (197 `not`), a stack overflow, in release and in debug |
| `the_reader_of_json_stops_a_deeper_text_by_itself`, in a DEBUG build | the test file of `c9188ad` stopped the debug test process in this test (a stack overflow: 127 levels of `not` on the 2 MiB of a test thread). The test now reads on a thread with 16 MiB: it is about the error of the reader, not about a stack |
| `no_record_of_this_build_is_deeper_than_100_levels` (`wal.rs`) | with the limit of a filter at 64: "the rule lets in a record of 133 levels" |
| `the_events_of_an_older_build_read_back` (`span.rs`) | written with the fix; with the old read put back (planted bug 67) it fails: 128 levels gave a span with no events |
| `a_record_deeper_than_the_reader_goes_stops_the_open`, `the_reader_reads_a_record_of_127_levels`, `the_stack_of_the_replay_is_enough` (`wal.rs`) | written with the fix; not run on the code before (they name what is new) |
| `a_record_of_an_older_build_with_a_deeper_value_still_replays` (`tests/references.rs`), changed | not run on the code before in its new form |
| `a_filter_nested_too_deep_gets_400` (the server), four cases in `testdata/query-examples.json` (32 levels are answered, 33 are refused; a `count` and a `findTraces`) | changed to the new numbers; they fail without the count of a query (planted bug 61) |

**The bound, measured: the JSON depth of the deepest record of each kind.** The depth is counted with a loop over the bytes of the record.

| Kind of record | The deepest value that the rule lets in | Levels of JSON |
|---|---|---|
| `Spans` (`write`, `upsert`) | `attributes` and `events` of 64 levels: objects, lists, and both by turns | 68 (64 and four around them) |
| `Scores` | a score with every text set (nothing nests) | 3 |
| `DeleteTrace` | a trace id | 1 |
| `DropBefore` | a time | 1 |
| `Delete` by a user or a session | a text | 2 |
| `Delete` by a list of ids | a list of texts | 3 |
| `Delete` by a filter | 32 levels of `and` (or `or`; or `and` down to a span condition), with a score condition or an attribute condition in the last filter | 69 (5 for a filter with no level, and two for each level) |

So the deepest record of this build has 69 levels, against a bound of 100 and a reader that stops at 128.

How it is proved, in two tests:

- `wal.rs`, `no_record_of_this_build_is_deeper_than_100_levels`. A record of each kind is encoded as the store encodes it (the same bytes with and without references, so the same in the spool). For a filter: EVERY way to nest a filter up to 5 levels (`and`, `or`, `not` of a trace filter; `anySpan`, `root`; `and`, `or`, `not` of a span filter; each with an attribute value of 0, 1 and 3 levels of lists; more than 3,000 filters) adds at most two levels of JSON for each level of the filter and one for each level of the value. So a filter of 32 levels is at most 5 + 2 x 32 = 69. Then 17 filters of the full 32 levels are measured one by one (`and` in `and`; `or`; `not`; `and` and `or` by turns; down to a span condition; a span condition first; a value with 1, 8 and 31 lists at the level where the rule still lets it): none is over 69, and for each, one level more is refused by the rule.
- `tests/depth.rs`, `the_deepest_record_of_each_kind_is_applied_again_after_a_crash`. The same on the FILES of a store with `Durability::Disk`, with pieces off and on: the deepest spans by `write` and `upsert`, scores, a delete of one trace, a delete by a user, a drop by time and a delete by each of 8 deepest filters. Every record in the log files is measured (the numbers of the table: `Spans` 68, `Scores` 3, `DeleteTrace` 1, `DropBefore` 1, `Delete` 69). Then the store is stopped and opened again, on a thread with a stack of 1 MiB: a copy of the folder as a crash leaves it for the records that wait for a commit; a child process that stops between the two commits for a drop and for a delete by filter (they commit by themselves). After the open, what each record says is in the store (the spans equal, the score, the traces gone). And the spool (`Durability::None` with pieces): its two records are measured, and the commit reads each span back from them.

A value with a list in an attribute condition is counted by the rule but is no accepted delete (a list is no value of an attribute condition: refused for that, before the log), so no file has such a record; the unit test measures it as if it were.

**The stack question (D108).** The reader of `serde_json` calls itself for each level of a text until its limit of 128, and only then gives its error. How much stack that takes was measured (`results/anu72-step3/replay-stack-probe.txt`: each parse in a process of its own, on a thread with a set stack; the smallest stack of a list on which the parse returned):

| The text (127 levels and more) | Debug build | Release build |
|---|---|---|
| `not` in `not`, a filter on traces | more than 2 MiB, at most 3 MiB | more than 512 KiB, at most 1 MiB |
| `and` or `or`, a filter on traces; `not` of a span filter | more than 1 MiB, at most 2 MiB | more than 256 KiB, at most 512 KiB |
| `and` of a span filter | more than 512 KiB, at most 1 MiB | more than 128 KiB, at most 256 KiB |
| lists in a value of an attribute condition; `events` and `attributes` of a span | more than 128 KiB, at most 256 KiB | at most 64 KiB |

A thread of Rust has 2 MiB when nobody sets its stack. So in a debug build a log record of 128 `not` stopped the process at `open` on such a thread, with the reader of `main` too (the review saw it on the code before this change).

What `open` needs now, and how it is made sure: `Wal::open` reads the records on a thread of its own with a stack of 16 MiB (`REPLAY_STACK`; the thread ends before `open` goes on). So `open` needs NO stack of its caller for the reader of JSON, whatever the log file holds. `the_stack_of_the_replay_is_enough` reads the deepest texts (60 to 5,000 levels; a span and each kind of nesting of a filter; with and without references) on a QUARTER of that stack, 4 MiB, in a debug and a release build. The records are applied on the thread of the caller, as before: the two store tests above open a store with the deepest records of this build on a thread with 1 MiB, in both builds. Not measured: an open on less than 1 MiB.

**A record of an older build** (from before the depth rule; `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `the_reader_reads_a_record_of_127_levels`). The reader reads 127 levels. A span of 65 to 123 levels in the log replays, and comes back with its attributes and its events from the replay, from its stored document after a commit and a reopen, in `get_span` and in an export line. A span of 124 to 126 levels (126 is the deepest that came in as JSON) is a record of 128 to 130 levels: a store with no pieces reads a record whole and does not open after a crash, "record N is whole but cannot be read", as with the code of `main` (`4adb084`; see "after the fifth review" for the words "as before"). A store that has or makes pieces reads a record span by span (the references of this change), and a span alone is three levels less than its record: there 124 to 126 are read, and come back with their events. 127 and more are the error in both. What is already in a commit (no crash) is not read from the log: a store with spans of 65 to 126 levels opens.

**The stored events (D109, `span.rs` `Fields::from_doc`).** The question: with the reader of `serde_json` and the rule of 64 levels, can a value that the store accepted, or that an older build accepted, fail at the read of the stored text of `events`? Found: no for this build (64 levels), and no for what an older build took as JSON (at most 126 levels). `the_events_of_an_older_build_read_back` stores a span with attributes and events of 1, 64, 65, 126 and 127 levels (as a replay stores it) and reads the same span back; 128 and 300 levels, and a text that is cut, give the error. What CAN fail there: a span of 128 levels or more that Rust code gave to an older build (the Rust API had no limit) and that was committed with no crash, and a damaged file. It was a span with no events; it is now an error that names the span and the trace. `get_trace` of a trace with one such span then fails whole.

**Planted bugs after the fourth review.** 26 planted, all caught (`results/planted-bugs-anu72-step3.jsonl`, the rows with `"step": "3a-1, after the fourth review"`; code at `0787b20`): three older bugs whose code this round moved (10, 26, 32: the loop that reads the log files, the read of the stored events), the bugs of the depth rule again (44 to 49, 51 to 59, 61), and seven new ones (62 to 68). Bug 60 is gone with its code, the reader of 200 levels. Where a row says that the run stopped with a stack overflow, the test process ended with a signal: a call went deeper than the small stack of the test, which is the bug.

| # | Bug | Caught by |
|---|---|---|
| 10 | The spool is replayed at `open` | `the_mark_and_the_spool`, `a_spool_that_cannot_be_emptied_stops_the_open`, `an_interrupted_spool_record`, `inflight_submit_after_partial_append_is_refused`, and 2 more |
| 26 | A replayed record gets the place of the record after it | `a_span_is_read_back_by_its_reference`, `a_failed_store_does_not_commit_on_the_timer`, `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, and 6 more |
| 32 | Finding 1, the code of `main`: the stored events of a span are read with the reader of `serde_json::Value` at every read | `json_values_survive_recovery`, `model_json` |
| 44 | Second review 5: the depth rule lets 65 levels in | `the_events_of_an_older_build_read_back`, `no_record_of_this_build_is_deeper_than_100_levels`, `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, and 1 more |
| 45 | Second review 5: the depth rule is asked when a record of the write log is applied again (a record of an older build stops the open) | `the_events_of_an_older_build_read_back`, `a_record_of_an_older_build_with_a_deeper_value_still_replays` |
| 46 | Second review 5, the code of `main`: `Store::add` does not ask the depth rule | `a_record_of_an_older_build_with_a_deeper_value_still_replays`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, the run of `tests/depth.rs` stopped: a stack overflow |
| 47 | Second review 5: the depth rule does not look at `events` | `no_record_of_this_build_is_deeper_than_100_levels`, `a_span_nested_deeper_than_64_levels_is_refused_before_the_log`, `the_deepest_record_of_each_kind_is_applied_again_after_a_crash`, `the_reader_of_json_stops_a_deeper_text_by_itself` |
| 48 | Second review 5, the code of `main`: a delete by a filter of any depth goes into the log | `a_delete_filter_nested_too_deep_is_refused_before_the_log`, the run of `tests/depth.rs` stopped: a stack overflow |
| 49 | Second review 5: the depth of a value does not count what is inside an object | `the_depth_of_a_value`, `no_record_of_this_build_is_deeper_than_100_levels` |
| 51 | Third review, the code before: the depth of a delete is counted after the delete was made into JSON (a step that calls itself for each level) | the run of `tests/depth.rs` stopped: a stack overflow |
| 52 | Third review, the code before: the levels of a delete are counted on its JSON, where an `and` is two levels and the envelope three more | the run of `tests/depth.rs` stopped: a stack overflow |
| 53 | Third review, the code of `main`: the filter of a query is not asked (`count`) | the run of `tests/depth.rs` stopped: a stack overflow |
| 54 | Third review: `search` copies the filter (a step that calls itself) before the depth is asked | the run of `tests/depth.rs` stopped: a stack overflow |
| 55 | Third review: the span conditions of a trace query itself (`root`, `any_span`) are not counted | `a_filter_of_32_levels_is_taken_and_33_are_refused` |
| 56 | Third review: a span condition of a trace filter is no level | `no_record_of_this_build_is_deeper_than_100_levels`, `a_filter_of_32_levels_is_taken_and_33_are_refused` |
| 57 | Third review: a value of an attribute condition is not counted | `no_record_of_this_build_is_deeper_than_100_levels`, `a_filter_of_32_levels_is_taken_and_33_are_refused` |
| 58 | Third review: the count of the levels of a filter starts at 1 (64 levels are refused) | `no_record_of_this_build_is_deeper_than_100_levels`, `a_filter_of_32_levels_is_taken_and_33_are_refused`, `the_deepest_record_of_each_kind_is_applied_again_after_a_crash`, `the_depth_rule_comes_before_every_other_return` |
| 59 | Third review, the code before: a span that the store refuses for its depth is dropped as it is (its drop calls itself for each level) | the run of `tests/depth.rs` stopped: a stack overflow |
| 61 | Third review, the code before: the filter of a query is not counted (`count`, `find_traces`): the server answers a filter of 65 levels | `query_examples` |
| 62 | Fourth review, the code before: the limit of a filter is 64 levels (a delete by 64 `and` is a log record of 133 levels) | `no_record_of_this_build_is_deeper_than_100_levels`, `a_delete_filter_nested_too_deep_is_refused_before_the_log`, `a_filter_of_32_levels_is_taken_and_33_are_refused`, `a_query_with_a_very_deep_filter_is_an_error` |
| 63 | Fourth review, the code before and of `main`: `write` and `upsert` answer `ReadOnly` before they ask the depth (the drop of the span they took over then calls itself) | the run of `tests/depth.rs` stopped: a stack overflow |
| 64 | Fourth review: the deepest record is over the bound: a span may have 97 levels (a record of 101) | `the_depth_of_a_value`, `the_events_of_an_older_build_read_back`, `no_record_of_this_build_is_deeper_than_100_levels`, `a_record_of_an_older_build_with_a_deeper_value_still_replays`, and 5 more |
| 65 | Fourth review: the deepest record is over the bound: a filter may have 48 levels (a delete of 101) | `no_record_of_this_build_is_deeper_than_100_levels`, `a_delete_filter_nested_too_deep_is_refused_before_the_log`, `a_filter_of_32_levels_is_taken_and_33_are_refused`, `a_query_with_a_very_deep_filter_is_an_error` |
| 66 | Fourth review, the code of `main`: the records of the log are read on the thread that calls `open` (a debug build: 128 levels of `not` are more than a stack of 1 MiB) | the run of `tests/depth.rs` stopped: a stack overflow (a debug build) |
| 67 | Fourth review, the code before and of `main`: a stored text of events that cannot be read gives a span with no events | `the_events_of_an_older_build_read_back` |
| 68 | Fourth review: a delete answers `ReadOnly` before it asks the depth of its filter | `the_depth_rule_comes_before_every_other_return` |

**Suites after the fourth review** (each log read; one script, while the planted bugs ran in three copies of the checkout; nothing timed).

| Suite | Switches off | `MAGPIE_TESTING_CUT_TEXTS=1` | cut and `MAGPIE_TESTING_SCAN_SEARCH=1` |
|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 243 passed, 0 failed, 11 ignored (19 files) | 243, 0, 11 | 243, 0, 11 |
| DEBUG build: the unit tests of `wal.rs`, `json.rs` and `span.rs` (`cargo test -p magpiedb --lib -- wal:: json:: span::tests`) | 21 of 21 | not run | not run |
| DEBUG build: `cargo test -p magpiedb --test depth` | 11 of 11 | not run | not run |
| DEBUG build: `cargo test -p magpiedb --test references` | 28 of 28 | not run | not run |
| `cargo test --release -p magpie-server` | 62 passed, 0 failed (9 of them are the S3 tests, which skip themselves with no MinIO; the next row runs them) | not run | not run |
| S3 on MinIO (`--test s3`, `S3_TESTS=require`) | 9 of 9 | not run | not run |
| Node (`npm ci && npm run build && npm test`) | 279 of 279 | not run | not run |
| Python (`unittest discover`) | 24 of 24 | not run | not run |
| `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks | not run | not run |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 | not run | not run |
| `bench/import/run.sh dev 256` | 8 of 8 checks, the two exports equal | not run | not run |
| `magpie-stress crash --durability disk --n 20` | 20 kills, 0 of 755 answered writes lost; 4,517 spans written with attributes and a reserved key, 3,014 with events | not run | not run |
| `magpie-stress crash --durability os --n 20` | 0 of 1,026; 6,077 and 4,051 | not run | not run |
| `magpie-stress crash --durability none --n 20` | pass (124 of 807 answered writes were not committed and are gone, as a store with no log says); 3,980 and 2,654 | not run | not run |
| `cargo check --workspace --all-targets` | 0 warnings, before and after the suites | | |
| `tests/build_check.rs` with `--features serde_json/arbitrary_precision` | 1 of 1 (every open refused) | | |

The core suite is 243 where it was 237: two tests more in `tests/depth.rs` (11), three more unit tests of `wal.rs` and one of `span.rs`. Node is 279 where it was 277 (the two examples of 32 levels that are answered). The crash results: `results/anu72-step3/stress-crash-3a1u-off-*.json` (558, 658 and 485 traces at the end, far under the 6,000 where the compare of spans becomes a sample). All of this ran on `0787b20`. The bench and import runs wrote their result files outside `results/`: their times are from a busy machine and are not results.

**Seen outside the task, not changed** (for a decision):

1. The two ways to read a record of spans do not go equally deep (above): with pieces a record of an older build with a span of 124 to 126 levels is read, without pieces it stops the open. Both are the reader of `serde_json`; the second is the behaviour of `main`.
2. The readers of JSON of a package call and of a request of the server run on the thread of their caller. By the table above, a JSON text of a query with 127 `not` needs more than 2 MiB of stack in a DEBUG build: a debug build of the server or of a package could be stopped by one request on a thread with 2 MiB. A release build needs at most 1 MiB for the same text (not tested on a running server; what stack the threads of the server and of Node have was not looked up).
3. `internals::SpanDocs::doc` (hidden, for the bench) takes a span over and has no depth check (the review).
4. `Fields::from_doc` reads `attributes` with `unwrap_or_default()`: an error there would be `null` with no word. No way to make it fail was found (attributes of 196 levels read back in a scratch run).
5. `get_trace` and an export now fail for a whole trace or a whole export when one stored span has events that cannot be read (D109). That is the decision "an error, not a missing field"; a way to read the other spans is not built.

**Not done, limits.** Nothing timed. A real store of an older build was not used: its records were written by hand in the form that every build writes. The stack numbers are from one machine and one compiler; another target can need more. The planted bugs 1 to 9, 11 to 25, 27 to 31, 33 to 43 and 50 were not planted again. One machine, macOS.

**Decisions: D107 (rewritten: two numbers, and the bound), D108 (the thread that reads the log), D109 (stored events that cannot be read).**

### F62, after the fifth review of change 3a-1 (2026-12-02): "merge after small fixes"; a crash before the first commit of a delete; the switches on the thread that opens; what an older build left in a log

The fifth review (another model, read-only, the diff `c9188ad` to `337abeb`) found no bug in the code of the store. Its verdict: merge after three small fixes, two in the tests and one in the words. All three are done. No file of `crates/core/src` changed in this round.

**1. The words "as before this change" named the wrong code.** The round before said: a record of an older build with a span of 124 to 126 levels stops the open of a store with no pieces, "as before this change". True against `main` (`4adb084`: the standard reader). Not true against `c9188ad`, the round before on this branch, which read such a record with its reader of 200 levels. That reader was never on `main` and never in a published build (nothing of Magpie is published), and it is out because it was not safe (fourth review). The words now name `main`.

What an older build can have left in a log, and what this build does with it. "Older build": a build of `main` from before the depth rule, or a build of this branch between two reviews. The record is in the log and in no commit (a crash before the commit); what is in a commit is not read from the log.

| Record of an older build | A store with no pieces | A store that has or makes pieces | `main` (`4adb084`) |
|---|---|---|---|
| a span of 65 to 123 levels | replays | replays | replays |
| a span of 124 to 126 levels (a record of 128 to 130) | the open is refused: "record N is whole but cannot be read" | replays | refused |
| a delete by a filter of 33 to 124 `not` (a record of up to 127 levels) | the delete is done | the delete is done | done |
| a delete of a record of 128 levels and more (125 `not`; 63 `and`) | refused, the same error | refused | refused in a release build; in a debug build a stack overflow on a thread of 1 MiB (the round before) |

The rows of the spans: `a_record_of_an_older_build_with_a_deeper_value_still_replays` (`tests/references.rs`). The rows of the deletes: the new test `a_delete_of_an_older_build_with_a_deeper_filter_is_applied_again` (33, 64, 123 and 124 `not`, pieces off and on; the record behind the delete is applied too) and `a_record_deeper_than_the_reader_goes_stops_the_open_with_an_error`. A refused open changes no file: the log is as it was. The column of `main` for the deletes of 33 to 124 `not` is from the code (the same reader and the same replay), not from a run of `main`.

One build of this branch (`c9188ad`, never on `main`) took a delete of 64 `and`, a record of 133 levels. This build refuses that record at the open. No way to read it is built: no store of a user can have it.

**A new number: the open DOES a delete of the log on the thread of its caller.** The reader of JSON has its own thread (D108), but the plan of a filter calls itself for each level, on the thread that calls `open`. Measured with the new test (one machine): a record with 123 or 124 `not` needs more than 1 MiB and at most 2 MiB of stack in a debug build, and at most 1 MiB in a release build (on 512 KiB the release test stopped with a stack overflow; an open with no such record was not tried on 512 KiB, so that is no number for the delete alone). 64 `not` are done on 1 MiB in both builds. A filter of this build has at most 32 levels (the deepest of each kind is done on 1 MiB in both builds: the test below). So the need is only for a record of an older build with more than 64 levels; the test opens those on 2 MiB in a debug build. Not changed.

**2. The crash test of the deepest delete did not reach the code that reads the filter and does the delete.** `the_deepest_record_of_each_kind_is_applied_again_after_a_crash` stopped its child between the two commits of the delete. The next open then FINISHES the delete from the commit of the first index, and passes the record of the log by. Now each case (8 deepest filters and the drop by time, pieces off and on) is opened twice: (a) the two indexes as they were BEFORE the delete (a copy that the child makes) with the log of the stopped child: no commit knows the record, so the open reads the filter from the log and does the delete; (b) the crash between the two commits, as before. Both on a thread of 1 MiB, release and debug. Planted bugs 69 and 70 (the open passes such a delete, such a drop by): both caught by (a), and (b) alone passes with them.

**3. The switch of pieces was not set on the thread that opened.** A switch of `testing` belongs to one thread, and a new thread starts with the value of the environment. The opens "on a thread of 1 MiB" of two tests ran with pieces off in an ordinary run, also in the cases named "cut true". The tests now set the switch on the thread that opens (`open_small`), and the crash-copy case asks which way the open read the log (`testing::read_back` answers only in a store that keeps references). With the switch not set on that thread the test fails at "cut true" (tried by hand, not a row of the planted bugs).

**The five things seen outside the task (the round before): what is decided.**

1. The two ways to read a record of spans, 3 levels apart: stays. It is about records of an older build only, and a refused open loses nothing.
2. The readers of JSON of a request and of a package call run on the thread of their caller: a ticket of its own (ANU-79), with the real threads of the server, of Node and of Python, debug and release. Not from this change: the same code is on `main`.
3. `internals::SpanDocs::doc` without the depth check: the same ticket. Hidden, for the bench.
4. `Fields::from_doc` and `attributes`: the same ticket. No way to make it fail is known.
5. A read fails whole when the events of one stored span cannot be read: stays (D109). A way to read the other spans is not built, and no span of a build with the rule can be such a span.

**Tests of this round.** `cargo test --release -p magpiedb --test depth`: 12 of 12. The same in a debug build: 12 of 12. Planted bugs 69 and 70: caught (`results/planted-bugs-anu72-step3.jsonl`, `"step": "3a-1, after the fifth review"`). The suites of the round before ran again on the merged code of the fourth round (`80d91cf`, the tree of `337abeb`): 31 steps, all passed, each log read. Core with the switch off, with the cut, with the cut and the scan search, and with the feature `pieces-default`: 243 passed, 0 failed, 11 ignored, each. Server 62 of 62; S3 on MinIO 9 of 9 (off and cut); Node; Python 24 of 24; the bench checks (`dev`, `live`, with the cut); the import check; `cargo check --workspace --all-targets` 0 warnings; the release check. The crash test, 20 kills each: disk 0 of 739 answered writes lost, os 0 of 1,023, disk with the cut 0 of 733, os with the cut 0 of 858, and `none` passes (a store with no log loses what it had not committed: 107 of 789, and 49 of 707 with the cut). After the test fixes of this round (`9f5f720`; no file of `src` changed): core with the switch off and with the cut, 244 passed, 0 failed, 11 ignored, each (one test more), and `cargo check` with 0 warnings. The other steps did not run again on `9f5f720`.

**Not done, limits.** Nothing timed yet (the timed run comes before the merge to `main`; its numbers get a part of their own). No run of `main` for the table above. One machine, macOS.

### F62, the timed run of change 3a-1 (2026-12-02): nothing is slower with the switch off; with the switch on and no write log, a store now pays what a store WITH a log pays on `main`: 5.3% of the load of `heavy`, over the rule of 5%

`results/anu72-step3/timed-3a1.sh`, new = `5a67c03`, old = `main` at `4adb084`. One machine (macOS, Apple silicon), AC power, nothing else running, the builds before the first round. Old and new back to back in each round; a number below is the median of the ratios new/old over the rounds (best to worst in brackets). 54 runs, every one ended with 0 and every query answer was checked. Raw files: `results/anu72-step3-timed-3a1/`.

**The load** (`ingest_seconds` of `bench/magpie/run.sh <set> zstd9-b1048576`):

| Data set | Case | Rounds | Old, s | New, s | New / old |
|---|---|---|---|---|---|
| `small` | switch off | 5 | 15.66 to 16.24 | 15.63 to 16.19 | 0.997 (0.993 to 1.000) |
| `small` | cut on, no log (the spool) | 5 | 15.98 to 16.32 | 16.30 to 16.52 | 1.013 (1.009 to 1.027) |
| `small` | cut on, with a log (`MAGPIE_DURABILITY=os`) | 5 | 16.33 to 16.49 | 16.27 to 16.56 | 1.000 (0.995 to 1.010) |
| `heavy` | switch off | 3 | 46.28 to 48.36 | 45.30 to 46.14 | 0.979 (0.949 to 0.993) |
| `heavy` | cut on, no log (the spool) | 3 | 52.65 to 52.87 | 55.31 to 55.68 | **1.053 (1.050 to 1.057)** |

**The import** (`bench/import/run.sh small 1024`, the seconds of the import of the shuffled export, 3 rounds): switch off 0.978 (0.939 to 1.017); with the cut and the spool 0.991 (0.976 to 1.034). The rule of 10% holds.

**The rest of the same runs** (not the subject of the gate): the size of the store is the same (1.000 in each case). Of 22 queries, the median of the ratios is 1.00 or 1.01 in each case; two single queries are over 1.05 by their median (Q2 on `heavy` with the switch off 1.06; Q1 on `small` with the cut 1.14: Q1 takes 0.005 ms). This change adds nothing to a read. The second load (`extra.ndjson`, upserts and scores): 0.978 to 1.044.

**The rule of the gate** (design, section 13): a load more than 5% slower: stop, and look for a cheaper copy of the pending spans, on paper first. Four cases hold. **One does not: `heavy` with the cut on and no log, 5.3% slower (5.0, 5.3 and 5.7 in the three rounds).** It is recorded as a loss, not as "close to the rule".

**Where the time goes** (one sample of the new load of `heavy` with the cut and no log: `sample`, 18.7 s of the load, 1 ms steps; the main thread of the bench makes the records). In the calls of `Store::write`: 5,179 ms in all; of them 4,458 ms the cut of the texts (`prepare_spans`: the tokenizer and the cut, in `main` since step 2), and about 720 ms the spool: 525 ms `serde_json` writes the span (most of it the walk over each byte of a text to find what needs an escape, and the copy into the buffer), 78 ms the two checksums, 115 ms the write to the file. One sample, one machine: shares, not exact times.

**It is the cost of a record of the write log, which `main` has too.** The spool is the same record, the same code, written with no flush (D104). So a store with pieces and no log does the work that every store WITH a log does on `main`. One load of `heavy` each with the cut on and a log (`mem-with-log/`, after the timed run, not a timed pair): old 54.8 s, new 53.9 s. Against the 52.7 s of old with no log, the log of `main` costs about 4% on `heavy`; the spool costs the same.

**Peak memory: the same story, and larger than the time.** The peak of the load process (`peak_rss_bytes`):

| `heavy`, cut on | Old (`main`) | New |
|---|---|---|
| no log | 801 to 812 MiB | 2,720 to 2,778 MiB (the spool) |
| with a log (one run each) | 2,723 MiB | 2,325 MiB |

With the switch off and no log: 837 to 850 MiB old, 840 to 846 MiB new. On `small` no case differs (the ratio new/old is 0.985 to 1.003 by case; in round 1 every run is at 1,119 to 1,146 MiB). So on `main` today, a load of `heavy` (batches of 1,000 spans of about 37 KB: a record of about 37 MB) with a log has a peak about 1.9 GiB over the same load with no log, and the spool brings a store with no log to the same peak. **The cause of the memory is not found**: the record is one buffer that grows by doubling and is freed after the append; that alone is not 1.9 GiB. Not measured: the same with batches of another size, and with the switch off and a log.

**What is decided (D110).** Change 3a-1 goes to `main`. With the switch off (every build that a user can have) nothing is slower and nothing takes more memory. With the switch on, the loss is the cost of making a record, and its remedy is in the code that makes a record (`Wal::encode`), not in what this change built: a cheaper record helps every store with a log too. That work is ANU-80: first find the cause of the peak memory, then the time (one checksum pass in place of two; the buffer at its size at once; a faster search for the bytes that need an escape, with the same bytes as today). It comes before gate 3b. The rule stays for gate 6: pieces do not become the default for a store with no log while its load of `heavy` is more than 5% slower than `main`.

**Limits.** One machine, one session. `heavy` has 3 rounds. The sample is one run. `heavy` with a log is one run for old and new, so its two times are no comparison. `real-*` data sets were not loaded here.

## F63. Pieces, build step 3, change 3a-2: one hour of a trace can be deleted and written again at a commit (a "rebuild"), and the store after it is the store without it. Forced by a test hook; every piece is still the span's own

**Status: BUILT, TESTED and COUNTED. Not timed** (the timed runs of the gate are for the main session, on a quiet machine). Date: 2026-12-02. Base: `main` at `0add860`. One machine (macOS). No number of this section is a time, but for two rough readings of a clock that are named as such. The design: `docs/DESIGN-PIECES.md` version 7, 3.2, 3.7, 5.1, check 5 of 12.1, and section 13, "Change 3a-2".

**What a store writes into its indexes did not change for any store of the product.** No code of the product marks an hour dirty before gate 3b (pointers). A test hook does, and with it a commit deletes hours of traces and writes them again. This change proves that such a rebuild changes nothing, before a pointer can make one happen.

**In plain words.** With pointers, a span can point to a piece of text that another span of its trace holds. When the span that holds the text is written again with other text, the store cannot always prove from memory that nothing points to the old text. Then the hour of that trace is "dirty": at the next commit the store deletes every document of that trace and hour and writes each one again with its texts whole. This change builds that step and the mark, with nothing that points yet.

**What is built** (`crates/core/src/store.rs`; the rules for the next agent: `crates/core/docs/agent-pieces.md`, "The rebuild").

1. **The dirty hours of a pending trace** (D111). `PendingTrace::dirty`: the hours, each with the place of the write that made the mark. A write to a dirty hour is not given to the index (`Writer::apply`); its fact, its reference into the write log and the delete of an `upsert` are made as for any write.
2. **The rebuild** (D112; `Writer::rebuild`, the first step of `commit_inner`). For each dirty trace hour, one at a time, with one searcher of the last commit: the committed documents of the hour, by document, without the span ids that an `upsert` of this commit replaced, and none after a `delete_trace`; one delete of the trace and hour, a half-open range with an open end where the hour line is no `i64`; then the adds.
3. **A committed document is copied as it is stored** (D113; `copy_document`): every stored value in its order, an integer as an integer; the values of a text and its end bytes as one value; the eight fields that are not stored from their columns. Never through `Span`.
4. **A pending span is read back from the write log or the spool** by its reference (change 3a-1, F62) and written through `to_doc` with no cutter, with the trace number that its trace already has (D114).
5. **A rebuild is not a write** (D115): the facts, the summary, the saved sums, the session rows and the span sizes of the commit payload are not touched.
6. **The test hook** `testing::DIRTY` (D116): with every span, or by a seed with one span in three. Counts: `testing::REBUILD_DONE`, `rebuild_counts`. Two kill points for the crash test. The hook and the kill points are off unless a caller arms them through `magpiedb::testing` (they start at zero; only the stress tool reads an environment variable for them). They are not compiled out of a release library: `testing` is public with `#[doc(hidden)]`, and a program linked to the release library can arm them (the review of part 2 did, and got the abort at both points). No server, package or option arms them (ANU-81).

`SCHEMA_VERSION` is 11. No new dependency, no new feature of a dependency, no new public API. `Wal::encode` and `Wal::append` are not changed.

**The stop rule of the gate: a store after a forced rebuild that differs from the store without. It was not met.** Every test compares with a CONTROL store that got the same calls with no rebuild and no cut (D117): the same reads (`get_trace`, `get_span`, the export, previews, summaries, session rows, sums from the saved rows and by a pass over the spans); the same documents, value for value (`testing::documents`: every stored value in its order, every column with the trace number, every entry of every word list with its count and positions; two documents of one span id as a multiset); the same `text_bytes` and `spans` in the commit payload. No store differed, in any run of this section, but for the one answer of "A weakness of `main`" below, which no test of this section asserts as equal.

**The model test, check 5** (`model_rebuild` in `crates/core/tests/model.rs`). 24 seeds; the even ones cut their texts; one seed in four marks with every span, the others by a seed; drops, deletes, traces that grow, JSON with the reserved keys, big numbers, times at the ends of `i64`, each durability, crash copies (a replay with rebuilds), read-only opens, an export loaded into a store that rebuilds. The control store gets every call that the store accepts, and after every commit the documents of the two are compared. One run of the test alone on the final code (`cargo test --release -p magpiedb --test model model_rebuild -- --nocapture`; the output is not kept; the counts move a little from run to run):

| Count, all stores of the 24 cases | |
|---|---|
| Trace hours marked dirty by the hook | 810 |
| Trace hours rebuilt | 800 |
| of them in a replay (the commit of `Store::open`) | 55 |
| Documents written by a rebuild: the copy of a committed document | 992 |
| Documents written by a rebuild: a pending span, read back by its reference | 1,320 |
| Documents given to the index and then deleted by a rebuild | 75 |
| Writes to a dirty hour that were not given to the index | 1,383 |
| Documents compared with the control store's as they are (no pieces: every rebuilt one) | 2,789 |
| Documents compared in their whole form (written with the cut on and not rebuilt) | 173 |

The test fails under a floor for each of these. **How long it takes, for the direction only**: 56.65 s for this run, alone, on AC power, with no other run of this work on the machine (a load average of about 2; the machine was not otherwise kept quiet). Other runs of the day, with builds of other work on the machine: 59 to 78 s. The whole model test file took 275 to 445 s in the suite runs of this section, with other builds on the machine.

**Would 12 seeds do?** No. With seeds 7000 to 7011 and the same floors, the UNCHANGED code fails: 24 documents were given to the index and then deleted by a rebuild (floor 30; the test stops at this first floor), and the counts it printed are under three more floors: 19 trace hours rebuilt in a replay (floor 20), 24 documents compared in their whole form (floor 80) and 1,333 as they are (floor 1,500); and no store of the 12 has `Durability::Disk` (0 spans read back from a log with `Disk`; the first such seed is 7014). The test with 12 seeds took 45.6 s in that run. So the planted bugs were not run with 12 seeds: there is no passing run to compare with. 24 seeds stay.

**The tests by name** (`crates/core/tests/rebuild.rs`: 14 tests and one that is ignored; each against a control store).

| Test | What it shows |
|---|---|
| `pending_rebuild_keeps_trace_num` | An hour with committed and pending spans, and an hour with pending spans only, in two traces; a span that was given to the index before the mark. Every rebuilt document is the control's, the trace number too; a trace query with a text condition on a span finds both traces; a drop takes the right spans; after a reopen with a purge; a trace that the writer does not remember |
| `rebuild_preserves_exact_cost_columns` | 18 costs whose nano-dollars do not come back through a float (4300341406454789 is one): after a rebuild that writes none of the spans, the three cost columns and the stored values are the same integers, and the sums agree (saved rows, a pass over the spans, the summary, the session row); after a reopen; after a purge |
| `rebuild_extreme_timestamp_hours` | Spans at `i64::MIN`, one above, at both sides of each hour line, at -1, 0, one under `i64::MAX` and at it; a rebuild of four hours: only the documents of that hour are written again |
| `upsert_then_write_in_two_hours` | `upsert(s, hour 1)` then `write(s, hour 0)` (two documents) and the other order (one), with no dirty hour, both dirty, and only the first one dirty; after the commit, a replay with rebuilds, a purge |
| `two_copies_of_one_span_id_survive_a_rebuild` | Two committed copies and two pending copies of a span are two documents each after it |
| `a_rebuild_after_a_delete_trace_adds_no_committed_document` | A `delete_trace` and new spans of the trace in one commit |
| `error_heavy_batches` | Spans of 390 KB whose weight is in the error text, the attributes and the events: read back one at a time; the largest thing read is one span |
| `one_oversized_batch_and_a_rebuild` | One batch larger than `max_queued_bytes`, with a write log and with the spool: 120 spans read back one by one |
| `a_replay_with_a_rebuild` | A crash with an `upsert` and a `delete_trace` in the log; the commit of the open rebuilds; `Os` and `Disk` |
| `a_panic_in_a_rebuild`, `a_read_error_in_a_rebuild` | The rebuild fails; a caller that waits for room in the queue is woken with an error; the store refuses writes and commits; no mark; the reopen applies the log again and is the control |
| `the_export_of_a_store_with_rebuilds_has_the_same_bytes` | 400 spans, 8 commits, the hook by a seed: four exports (all, by text, by trace, by time) have the same bytes |
| `the_hook_marks_by_a_seed` | The seed marks 15 to 45 of 90 spans, and the same seed the same spans |
| `two_texts_of_one_span_id_and_a_rebuild`, and ignored: `a_long_preview_takes_the_same_copy_after_a_rebuild` | "A weakness of `main`", below |

In other files: `a_rebuild_copies_every_field_that_is_not_stored` (a unit test of `store.rs`: the copy list against the schema); `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`) and `nothing_private_reaches_the_store` (`tests/mask.rs`), each with a second part on stores that cut and rebuild, with a write log and with a spool; and seven tests of change 3a-1 in `tests/references.rs` that the design gives "a forced rebuild" and that had `testing::read_back` in its place: each keeps its first form and runs a second time where the commit rebuilds (`a_bad_checksum_at_read_back_marks_the_store`, `a_marked_store_opens_after_the_mark_is_removed`, `a_transient_read_failure_replays`, `log_rotation_with_a_queued_tail`, `repair_keeps_the_references`, `second_writer_cannot_clear_spool`, and `a_span_read_back_is_not_priced_or_masked_again`).

**Privacy** (the design, 12.3; the places that exist before the pointers). `the_bytes_are_gone_after_a_purge`, for `Os`, `Disk` and `None` (the spool), with LZ4 so that a raw search of the files sees the stored text: a secret word in a document that a rebuild wrote again (and so in its old copy, a dead document); in an old version that an `upsert` replaced; in a span that was accepted and not committed when the delete came (in the log, or in the spool). After `delete_user` and `purge_deleted`: no segment has a deleted document, and no file of the store folder, the folders of the log and of the spool too, holds a secret; no word list has one. `nothing_private_reaches_the_store`, for `Os` and `None`: with a mask policy no file holds a secret before the first commit (the log, the spool), after a rebuild from pending spans, after a rebuild that copies committed documents, after the close, and after a replay with rebuilds by a store with no policy; a control with no policy has every secret in the log or the spool, so each check can fail. Not there, because nothing makes them before gate 3b: a piece that other spans point to, a word only in the words field or only in a stitch, a stored preview. **Limit (the review of part 2):** the purge test turns the dirty mark on before its first write, so every document it stores is written whole at the commit: it stores no piece and no end bytes (a probe of the review: 0 own pieces and 0 end bytes with the mark on from the start, 5 and 6 with it off). It proves that the old copies of a rebuild and the pending spans of the log and the spool are gone after a purge; it does NOT prove it for a secret in a stored piece or next to a cut. That test (commit the documents with the cut on and the mark off, check their pieces, then mark, rebuild, delete and purge) is a precondition of gate 3b (`docs/DESIGN-PIECES.md`), because pieces reach a customer's disk only from gate 3b.

**The limit is covered (2026-12-02, after this section; a precondition of gate 3b, ANU-72).** A new test, `the_bytes_of_stored_pieces_are_gone_after_a_purge` (`tests/delete.rs`), for `Os`, `Disk` and `None` (the spool), with LZ4. (1) It commits a trace with the cut on and the dirty mark OFF, and reads what is stored (`testing::pieces_of`, `testing::documents`): span r has 4 own pieces in 4 values and 6 end bytes, span v 5 own pieces in 5 values and 6 end bytes, for each durability (`cargo test --release -p magpiedb --test delete the_bytes_of_stored_pieces -- --nocapture` prints them). The values and the end bytes, one after the other, are the text. A secret is inside one stored piece (a word before it and after it in the same value), one is the last word of a piece or the first of one, one is inside a piece of v. (2) Then the mark on (`testing::dirty`) and a commit that rebuilds the hour: r is copied whole (one value, no end bytes), and its old copy with the pieces and the old v (replaced by an `upsert`) are dead documents of a segment that keeps 100 live documents of other users. (3) `delete_user` and `purge_deleted`: no segment has a deleted document, no file of the store folder (the log and the spool too) holds a secret, and no word list has one. The old test is unchanged; its doc comment now says that it stores no piece.

Planted bugs (`results/planted-bugs-anu72-step3.jsonl`, step "3b precondition: purge with stored pieces"; the script `results/anu72-step3/plant-3b-pre.py`, run in a scratch copy at `b8ea820`; it runs the old and the new purge test): 4 of 4 caught. Bug 1, a store with the cut marks its hours dirty from the open (as the old test did, so no piece is stored): caught by the NEW test only, at its check of the pieces ("span r stored no pieces: 0 own, 1 values, 0 end bytes"); the old test passes with it. Bug 2, the purge writes again only the segments to which the last commit with deletes gave deleted documents (so it skips the segments of the old copies of a rebuild); bug 3, the delete of a rebuild is lost (the old copy with its pieces stays a live document); bug 4, a file of the log or the spool is not removed at its commit: caught by both tests. Limits: one machine; every piece is the span's own. A piece that other spans point to, a word only in the words field or in a stitch, and a stored preview are made only from gate 3b on: their purge test comes with that code (the design, 12.3). The suites (2026-12-02, at `cf2d458`): `cargo test --release -p magpiedb -- --test-threads=4` 269 passed, 0 failed, 12 ignored, and the same with `MAGPIE_TESTING_CUT_TEXTS=1`; `cargo check --workspace --all-targets` 0 warnings. The six tests of `tests/delete.rs` again on the last code, plain and with the cut: pass; the new test alone 10 times in a row: pass.

**The crash test with forced rebuilds** (`magpie-stress crash --rebuild N`). The children and the parent mark hours dirty. Two kills in three are kill points inside a rebuild: the child stops itself (an abort) after the delete of a rebuild, or between two of its adds. After each kill the parent opens the store (a replay, with its own rebuilds) and compares every span, summary, saved sum and session row with its model. The parent counts a kill at a point from the signal and the point it asked for: the child sends no mark before its abort, so an abort elsewhere in that run would be counted as the point too (the review of part 2; ANU-81). The review's own probes reached both points.

| Result file (`results/anu72-step3/`) | Durability | Cut | Hook | Kills | after the delete of a rebuild | between two adds | between the two commits | Answered writes lost | Trace hours rebuilt in the replays | Pending spans read back in them |
|---|---|---|---|---|---|---|---|---|---|---|
| `stress-crash-3a2-all-big2-os.json` | os, every trace a big one | on | every span | 20 | 7 | 6 | 1 | 0 of 256 | 382 | 1,797 |
| `stress-crash-3a2-cut-disk.json` | disk | on | seed 7 | 20 | 7 | 6 | 2 | 0 of 202 | 290 | 1,470 |
| `stress-crash-3a2-cut-none.json` | none | on | seed 7 | 20 | 7 | 6 | 4 | pass: one whole state of the model after each kill (269 of 327 were not committed and are gone, as a store with no log says) | 0 | 0 |
| `stress-crash-3a2-cut-os.json` | os | on | seed 7 | 20 | 7 | 6 | 3 | 0 of 257 | 338 | 1,715 |
| `stress-crash-3a2-off-disk.json` | disk | off | seed 7 | 20 | 7 | 6 | 0 | 0 of 318 | 334 | 1,694 |
| `stress-crash-3a2-off-none.json` | none | off | seed 7 | 20 | 7 | 6 | 2 | pass: one whole state of the model after each kill (350 of 435 were not committed and are gone, as a store with no log says) | 0 | 0 |
| `stress-crash-3a2-off-os.json` | os | off | seed 7 | 20 | 7 | 6 | 1 | 0 of 256 | 338 | 1,715 |

With `none` the parent rebuilds nothing: there is no log to apply again, and the spool is thrown away at the open (F62). The counts are of the parent only (the replays). No copy of a committed document was made in a replay of these runs: the count is 0 in each of the seven files (why, was not looked into). So the crash test checks the replay of pending spans and of documents given to the index before the mark (317 to 353 of them in each run with a log and a seed), not the copy path after a crash; `a_replay_with_a_rebuild` and `upsert_then_write_in_two_hours` copy committed documents in a replay. What the children rebuilt before each kill is not counted.

**One rebuild of one hour of 100,000 spans** (`a_trace_of_100000_spans_work_count`: `magpie-stress bigtrace-work --tag 3a2-rebuild --rebuild`, `results/anu72-step3/bigtrace-work-3a2-rebuild.json`; AC Power). One trace in one hour, alone in a store, loaded with no rebuild; then one more span of the trace with the hook on. After it the summary and the session row were checked and every span was compared through the export.

| Spans of the hour | Cut | Bytes of their texts | Trace hours rebuilt | Column visits | Stored documents read | Copies written | Pending spans read back | Bytes put together | Span documents read for the facts | Facts summarized again | Span segments | The commit that rebuilds, a rough clock |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 10,000 | off | 762,878 | 1 | 10,000 | 10,000 | 10,000 | 1 | 762,878 | 0 | 0 | 3 to 1 | 0.8 s |
| 100,000 | off | 7,828,872 | 1 | 100,000 | 100,000 | 100,000 | 1 | 7,828,872 | 0 | 0 | 9 to 1 | 2.3 s |
| 100,000 | on | 327,708,490 | 1 | 100,000 | 100,000 | 100,000 | 1 | 327,708,490 | 0 | 0 | 16 to 1 | 7.3 s |

The column visits and the stored documents read are the documents of the hour, each once. The facts are not read from the index again and the summary is not made from scratch: a rebuild is not a write. "No owner is asked for" has no count: there is no pointer and no resolver. **The last column is no result**: one reading of a wall clock, on a machine that was not kept quiet, for the direction only (seconds, not minutes, for 100,000 documents). The old segments lose every document, so they go as whole files: the hour is in one new segment after it.

**The segments and time** (`magpie-scale touch`, on 2,000,000 spans of 1 KB that the scale tool loads in time order; `results/anu72-step3/segments-3a2-no-rebuild.json`, `touch-3a2-upsert.json`, `touch-3a2-rebuild.json`). "Segments that cover one moment" is `depth_mean` of `magpie-scale segments`.

| Run | Traces touched | Span segments | Segments that cover one moment | at most | Dead documents |
|---|---|---|---|---|---|
| No rebuild, no upsert (the load alone) | | 8 | 1.0 | 1 | 0 |
| A plain `upsert` of the oldest span of one trace in 100 (today) | 1,736 of 173,570 | 19 | 1.995 | 2 | 1,736 |
| The same calls with the hook on: the hour of that span of its trace is rebuilt | 1,736 of 173,570 | 19 | 1.995 | 2 | 19,565 |

With no rebuild the value is 1.0, as today (the stop rule "above 1.0 with no rebuild" is not met). With rebuilds it is 1.000 times the value with plain upserts (the stop rule: more than 1.1 times). A rebuild writes more documents again: 17,829 copies and 1,736 pending spans for 1,736 trace hours, where the plain run wrote 1,736 documents. **What the overlap costs** (lists that stop early, retention by whole files), and what the documents that are written again cost in merges, **is not measured** (D119). The data of `bench/import` was not used for this: it is in random time order, where every segment covers the whole range before any rebuild.

**Planted bugs: 31, all caught on the final code** (`results/anu72-step3/plant-3a2.py`, in two copies of the checkout at `93bd574`; the rows are in `results/planted-bugs-anu72-step3.jsonl` with `"step": "3a-2"`; the rows of the first run, on `d1ac553`, are there too). 1 to 12 and 14 to 16 are the table of the design (13 is of gate 3b: it needs the resolver). 17 to 21 are the second fault of a bug of the table. 22 to 32 are more bugs of the same code, of its hook and of its tests.

| # | Bug | Caught by |
|---|---|---|
| 1 | A rebuild reads one document for each span id | `two_copies_of_one_span_id_survive_a_rebuild`; `model_rebuild` |
| 2 | A rebuild leaves out the pending spans of the hour | 14 tests of `tests/rebuild.rs`; `model_rebuild` |
| 3 | A rebuild adds a committed document whose span id is in `replaced` | 4 tests of `tests/rebuild.rs`; `model_rebuild` |
| 4 | The delete of a rebuild is given after its adds | 14 tests of `tests/rebuild.rs`; `model_rebuild` |
| 5 | The delete of a rebuild has no hour (it kills the trace) | 6 tests of `tests/rebuild.rs`; `model_rebuild` |
| 6 | The hour of the delete of a rebuild is a closed range (it takes the first millisecond of the next hour) | `rebuild_extreme_timestamp_hours`, `the_hook_marks_by_a_seed`; `model_rebuild` |
| 7 | A committed document goes through `from_doc` and `to_doc` | `rebuild_preserves_exact_cost_columns` |
| 8 | A field that is not stored is left out of the copy: `trace_num` | 9 tests of `tests/rebuild.rs`; `model_rebuild` |
| 9 | A rebuild calls `Facts::take` for the pending spans of its hour (the summary, the saved sums and the session row move) | 12 tests of `tests/rebuild.rs`; `model_rebuild` |
| 10 | A rebuild counts its documents in `Writer::spans` and `text_bytes` | 11 tests of `tests/rebuild.rs` |
| 11 | A write to a dirty hour is also given to the index after the delete of the rebuild (a span two times) | 14 tests of `tests/rebuild.rs`; `model_rebuild` |
| 12 | After a `delete_trace` a rebuild adds the committed documents again | `a_rebuild_after_a_delete_trace_adds_no_committed_document`, `a_replay_with_a_rebuild`; `model_rebuild` |
| 14 | Two marks of one hour give two rebuilds in one commit | 13 tests of `tests/rebuild.rs` |
| 15 | A pending span that a rebuild writes again gets no `trace_num` | 13 tests of `tests/rebuild.rs`; `model_rebuild` |
| 16 | The copy of a committed document also copies `r_in_end` and `r_out_end` | 9 tests of `tests/rebuild.rs`; `model_rebuild` |
| 17 | Bug 6, second fault: the lines of the hour wrap at the ends of `i64` | `rebuild_extreme_timestamp_hours` |
| 18 | Bug 6, second fault, another form: the lines of the hour stop at the ends of `i64` (the span at `i64::MAX` is outside its hour) | `rebuild_extreme_timestamp_hours` |
| 19 | Bug 8 for another field: `has_error` is left out of the copy | 9 tests of `tests/rebuild.rs`; `model_rebuild` |
| 20 | Bug 8 for another field: `total_tokens` is left out of the copy | 9 tests of `tests/rebuild.rs`; `model_rebuild` |
| 21 | Bug 15, second fault: a pending span that a rebuild writes again gets a new trace number | 13 tests of `tests/rebuild.rs`; `model_rebuild` |
| 22 | The hour of a committed document is made by a division that rounds to zero (a span at -1 is taken into hour 0) | `rebuild_extreme_timestamp_hours`; `model_rebuild` |
| 23 | The hour of the mark is made by a division that rounds to zero (a span at -1 marks hour 0, and no rebuild adds it) | `rebuild_extreme_timestamp_hours`; `model_rebuild` |
| 24 | The copy of a committed document adds its two texts after every other stored value | `error_heavy_batches`; `model_rebuild` |
| 25 | A rebuild cuts the text of a pending span again (it must be written whole) | 10 tests of `tests/rebuild.rs` |
| 26 | A write to a hour that is dirty is given to the index, and the rebuild leaves it out (the delete of the rebuild kills it) | 14 tests of `tests/rebuild.rs`; `model_rebuild` |
| 27 | An error of a rebuild is dropped: the commit goes on without the documents that the rebuild did not write | `a_read_error_in_a_rebuild` |
| 28 | The code before ANU-64: a writer thread that ends by a panic (here: in a rebuild) does not wake the callers that wait for room in the queue | `a_panic_in_a_rebuild` |
| 29 | The hook with a seed marks with every span (the seed is not used) | `the_export_of_a_store_with_rebuilds_has_the_same_bytes`, `the_hook_marks_by_a_seed`; `model_rebuild` |
| 30 | Review of part 1: a field that is not stored is forgotten in the copy list of a rebuild (`has_output`) | 9 tests of `tests/rebuild.rs`; `store::tests::a_rebuild_copies_every_field_that_is_not_stored` |
| 31 | The mask runs after the log record is made: the write log and the spool hold the text as it came, and a rebuild writes that text into the index | `nothing_private_reaches_the_store` |
| 32 | A file of the write log or of the spool is not removed at the commit that holds its records (it is forgotten) | `the_bytes_are_gone_after_a_purge` |

Two notes of the review of part 1 on these rows, as they are. Bug 25 (a rebuild cuts a pending span again) passes `model_rebuild`: the compare takes any document that still has pieces in its whole form, so the model does not prove by itself that every rebuilt document is whole; the counts of whole documents in `tests/rebuild.rs` catch it. Bug 14 passes the model too and is caught by the counts. Bug 26 couples two faults (the write is given to the index, and the rebuild leaves it out): its catch does not prove by itself that a write to a dirty hour is not given to the index, because such a document is deleted by the rebuild and the final documents are the same; only the count "writes to a dirty hour that were not given to the index" holds that rule. And a row keeps the names of the tests that failed, not the line of the assert.

**All suites on the final code** (`93bd574`; each log read; one script ran them one after the other while the planted bugs ran in two other copies of the checkout).

| Suite | Result |
|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 260 passed, 0 failed, 12 ignored (20 files) |
| the same with `MAGPIE_TESTING_CUT_TEXTS=1` | 260 passed, 0 failed, 12 ignored |
| the same with `MAGPIE_TESTING_CUT_TEXTS=1 MAGPIE_TESTING_SCAN_SEARCH=1` | 260 passed, 0 failed, 12 ignored |
| `cargo test --release -p magpie-server` | 62 passed, 0 failed; the 9 tests on S3 did not run (no MinIO binary on this machine) |
| `cargo check --workspace --all-targets` | 0 warnings |
| `bench/magpie/run.sh dev zstd9-b1048576` | 22 of 22 checks, exit 0 |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 12 of 12 checks, exit 0 |
| Node (`npm ci && npm run build && npm test`) | 279 passed, 0 failed |
| Python (`maturin develop`, `unittest discover`) | 24 tests, OK |

One of the ignored tests is new: `a_long_preview_takes_the_same_copy_after_a_rebuild`. The benchmark result files went to a folder outside the repo (`RESULTS=`). The suites did not run with the hook on for every store: the hook is a switch of a thread, and there is no variable for it (the library reads none for it).

**A weakness of `main` that a rebuild shows: the long preview of a trace with two documents of one span id (ANU-82, D118).** A list of traces gives a preview of the input and the output of each trace. Up to 200 characters it comes from the summary, which keeps the text of the span that the rules of the summary pick. For more than 200 characters the store reads a stored span by trace id and span id, and takes the FIRST live document with that span id in the order of the index; it does not ask for the start of the span that the summary picked (`query.rs` `trace_texts`, `stored_texts` with `started_at: None`). A span id has two live documents when `write` gives it twice. The model test keeps such copies identical. When they have different texts, the answer follows the order of the documents.

The reproduction on a plain store of `main`, with no hook and no cut (three calls, two answers; a scratch test, run on 2026-12-02):

1. `upsert` the span s of trace t, start 3,600,006 (hour 1), input 90 words "w0upserted w1upserted ..".
2. `write` the span s of trace t, start 6 (hour 0), input 90 words "w0written w1written ..".
3. `commit`.

Then `find_traces` with `preview_chars: 200` gives the root s at 6 and a preview that starts with "w0written", and with `preview_chars: 201` a preview that starts with "w0upserted": two answers of one store that do not agree. A merge can change which one a long preview gives; a rebuild does too, because it writes documents again.

The review of part 1 (another model, read-only) found the code of the rebuild sound and named this as its one thing to fix now, with a case of its own: `upsert` the child o at 20 and the root s at 10 with text A; `write` a second root s at one hour and 10 with text B, and ten children in that hour; commit; then, with the dirty mark on, `upsert` o with another text. Hour 0 is rebuilt, the copy of s with A is in a new segment, and the old segment with B comes first. The test `two_texts_of_one_span_id_and_a_rebuild` runs it and asserts what is true: the documents of the two stores are the same, the preview of 200 characters is A in both, and the control gives A for 201. The ignored test `a_long_preview_takes_the_same_copy_after_a_rebuild` asserts what is not. Run once with `--ignored` it fails with:

`the preview of 201 characters: the store with the rebuild gives B (the second document of the span id, at one hour and 10), the control store gives A (the root at 10, which gives the summary its preview)`

**The decision (main session, 2026-12-02): not fixed in this change.** It is a weakness of `main`; its fix is one rule for every place that picks one of several documents of a span id, it may need a stored value, and it is designed in ANU-82. Change 3a-2 can go to `main` with it open, because a rebuild runs only behind the test hook. **The fix is a precondition for the merge of gate 3b**: with pointers on, a rebuild is a thing that a normal write causes. The ignored test must pass first. Until then `upsert_then_write_in_two_hours` gives its two versions of a span the same texts, and says so.

**What differs from the design** (version 7). The list is in `docs/DESIGN-PIECES.md`, section 13, "Change 3a-2", "What differs from the design": the test files; the counts as a list of their own and without the counts that need the table or the resolver; the hook marks only the hour of the span that is written; the dirty set is a map with the place of the mark; no resolver in the copy; the trace numbers of the model for stores with no timer only; the whole form of a document that still has pieces; the kill points as an abort of the child; the store of the scale tool for the count of the segments.

**Limits, and what is not done.**
- **Nothing is timed.** The gate has no timed rule of its own. With the hook off (every store of the product) the code that is new on the way of a write is: for each span, one load of an atomic (`forced`) and two looks into an empty map (`PendingTrace::dirty`); for each commit, one pass over the pending traces to find a dirty hour. What that costs is not measured.
- No hard case is made by the product: every mark is the hook's. The hook marks the hour of the span that is written, so an hour that gets no write in a commit is never rebuilt by it (with pointers, an `upsert` that moves a span to another hour makes the OLD hour dirty).
- A failure in the MIDDLE of a rebuild is tested by the kill points of the crash test only (a kill, then a replay). The panic of `a_panic_in_a_rebuild` comes before the first delete, and the read error of `a_read_error_in_a_rebuild` at the first read, with no committed document in the hour: backlog, below.
- The long preview: above.
- A rebuilt hour is not PLAIN for ever, as it will be with pointers: with every piece own there is nothing to keep it from a cut at the next write. The test `plain_is_the_end` is of gate 3b.
- The suites did not run with S3 (no MinIO binary here). One machine, macOS; Linux by the same calls, not run.

**For the backlog (ANU-81).** Cases that need an input no real client sends, or hardening with no known way to fail; not fixed here.
1. (The review of part 1.) A failure in the middle of a rebuild is not tested in `crates/core/tests`, only at its start: `a_panic_in_a_rebuild` panics before any delete, and `a_read_error_in_a_rebuild` fails the first read in a store with no committed hour; both would pass with the loop of the committed copies taken out. The case to add: a committed hour and two pending spans, `READ_BACK` off, `FAIL_READS=0b110` (one read, then two failures), and a panic after the first add; then the old commit is what readers see, later commits are refused, and the reopen has every answered write. (The crash test of this section stops children after the delete and between two adds, and found nothing.)
2. (The review of part 1.) A field added to the schema later and forgotten in the copy list: closed in this change by `a_rebuild_copies_every_field_that_is_not_stored`. Left: a STORED field whose value a physical copy must not take as it is (as the end bytes) has no such guard; no field of today is one.
3. (The review of part 1, on the planted bugs.) Bug 25 is caught only by the counts of whole documents, bug 26 only together with a second fault; "a write to a dirty hour is not given to the index" is held by a count, not by a look at what the index writer got.
4. The long preview with two documents of one span id that have different texts (above): ANU-82, not ANU-81; a client makes it with `upsert` of a span and then `write` of the same span id with another start and another text.
5. `testing::dirty` on an open store that keeps no references fails the next rebuild of that store ("has no reference"). Only a test can call it.
6. A rebuild holds the document addresses of one hour and the references of its pending spans in memory (8 and 24 bytes each), and reads the pending spans one at a time: no bound was measured for a trace hour of millions of spans.
7. The crash test made no copy of a committed document in a replay (the count is 0 in all seven runs; why, was not looked into): the copy path after a crash is tested by `a_replay_with_a_rebuild` and `upsert_then_write_in_two_hours`, not by random kills. A crash test whose model writes spans of an old hour after a commit would cover it.

**Decisions: D111 to D119.**

## F64. A record of the write log: most of the 2.7 GiB peak was memory that the program had given back and the allocator of macOS kept; a record is now held in blocks of at most 1 MiB (ANU-80)

**Status: BUILT and TESTED. NOT TIMED YET** (the timed run needs a quiet machine: `results/anu80/timed.sh`). Date: 2026-12-02. Base: `main` at `0add860`. One machine (macOS 26.5, Apple silicon, 24 GB of memory), NOT quiet: another helper built and ran tests the whole time. So every time in this section is "for the direction only", and no number here is a result of a timed run. The memory numbers are of single runs. Raw files: `results/anu80/` (its README says what each file is).

**The question** (F62, the timed run; D110). A load of `heavy` (126,502 spans, 4.76 GB of JSON lines, batches of 1,000 spans: a record of about 37 MB for each batch) peaks at 0.8 GiB when no record is made, and at 2.7 GiB when one is: with a write log, and with the spool. The record is one buffer that is freed after the append. That does not explain 1.9 GiB.

**The cause, in the tested loads of `heavy` on macOS: most of the excess memory was not in the counted Rust allocations. The program had given it back, and the allocator of macOS kept it.**

A record was one `Vec` that started at 16 bytes and grew by doubling. For 37 MB that is a chain: the buffer is asked for again at 1, 2, 4, 8, 16, 32 and 64 MiB, and each time the allocator can give a new block, copy the bytes and take the old block back. The allocator of macOS does not give a big block back to the system at once. It keeps it for a later request (`vmmap` names these blocks `MALLOC_LARGE (empty)`), and their pages stay in the memory of the process. The chain of the next batch did not get those blocks: the kept blocks grew to 2 GiB and more.

The proof, each step measured:

1. **Reproduced.** `CUT=1 MAGPIE_DURABILITY=os bench/magpie/run.sh heavy zstd9-b1048576` at `0add860`: peak 2,766 MiB (`before/run-cut-os-*.json`; F62 had 2,723 MiB).
2. **The counted Rust allocations against the memory of the process.** A scratch build of the bench with an allocator that counts the bytes asked of the global allocator of Rust (every `alloc`, `realloc` and `dealloc`; `scratch.diff`; it counts a `realloc` as the new size at once, so not the moment when the old and the new block are both there in a moving `realloc`, and it does not count stacks, mapped files or the slack of the allocator), a sample of the process every 50 ms, and `vmmap -summary` every 6 s (`before/probe-*.txt`, `before/vmmap-*.txt`). The load of `heavy` alone:

| Case | Most counted Rust allocations at one moment | Peak resident memory | `MALLOC_LARGE (empty)`, the largest sample: virtual / resident | Blocks grown to 1 MiB or more (`realloc`) |
|---|---|---|---|---|
| no record (the cut switch off, no log) | 256 MiB | 843 MiB | 20.5 / 19.5 MiB | 145 |
| a write log, the switch off (what every store with a log does) | 300 MiB | **2,841 MiB** | 2.9 / 2.0 GiB | 923 |
| a write log, the cut on | 273 MiB | 2,233 MiB | 2.0 / 1.4 GiB | 930 |
| the spool (the cut on, no log) | 272 MiB | 2,043 MiB | 1.7 / 1.3 GiB | 930 |
| a write log, the cut on, `MallocLargeCache=0` (the allocator keeps no big block) | 272 MiB | **770 MiB** | none | 930 |
| a write log, the cut on, batches of 100 spans (records of 3.7 MB) | 203 MiB | 1,007 MiB | 252 / 161 MiB | 3,748 |
| a write log, the cut on, batches of 4,000 spans (records of 150 MB) | 573 MiB | 2,235 MiB | 1.1 / 1.0 GiB | 458 |

   The counted Rust allocations were never over 300 MiB with batches of 1,000 spans. With no record the peak is already 843 MiB against 256 MiB counted (mapped files of the store, stacks, the slack of the allocator: not looked into one by one); a record adds 1.2 to 2.0 GiB to the peak and under 50 MiB to the counted allocations, and most of that excess is in big blocks that the program gave back (`MALLOC_LARGE (empty)`: 1.3 to 2.0 GiB resident). A record adds about 6 steps of growth of 1 MiB or more to each batch ((930 - 145) / 127 batches). (`vmmap` looks every 6 s, so its largest sample is not the peak; the footprint of the process, `phys_footprint`, counts these blocks too: 1.5 to 2.4 GiB at its largest sample.)
3. **With the cache of the allocator off, the peak is gone**: 770 MiB, with the same code and the same 930 steps of growth. `MallocLargeCache=0` is a switch of the allocator of macOS for a test like this one. It is not a remedy.
4. **The buffer alone gives the same picture**, in a program that does nothing else (`alloc-bench` in `scratch.diff`: 127 buffers of 35 to 39 MB, each filled 37 KB at a time and given back; `before/alloc-bench.txt`):

| How the buffer is made | Most counted Rust allocations | Peak resident memory | With a second thread that asks for blocks of 1 MiB and gives them back |
|---|---|---|---|
| by doubling from 16 bytes (the old code) | 72 MiB | **2,300 MiB** | 2,358 MiB |
| one buffer at its exact size at once | 37 MiB | 222 MiB | 274 MiB |
| blocks of 1 MiB | 38 MiB | 81 MiB (41 in an earlier run) | 143 MiB |
| by doubling, `MallocLargeCache=0` | | | 94 MiB |

5. **The size of the batch** (the last two rows of the table of step 2): with records of 3.7 MB the kept blocks are 0.25 GiB at their largest sample, with 37 MB 2 GiB, with 150 MB 1.1 GiB. Why less with the largest records: not looked into.

Not looked into: WHY the allocator does not give the kept blocks to the next chain (its source was not read). The table of step 4 shows that it does not. Not measured: Linux. The allocators there give big blocks back to the system in another way; the peak can be absent there. The fix does not depend on the answer: it asks for less.

**What it means.** This was not a matter of pieces. In the tested workload (loads of `heavy` on macOS: batches of 1,000 spans of 37 KB, records of 37 MB) a store with a write log had it with the cut switch off too, since the log is in the engine: the second row of the table is the product with its normal settings and a log. Other batch sizes gave other sizes of kept blocks (step 5); other workloads, and Linux, were not measured. It is not a leak: the kept blocks were never over 2.0 GiB resident in a sample, and they go down again within one load (the samples of one load go up and down). But a process that the system counts at 2.8 GiB while its counted Rust allocations are 0.3 GiB is a process that an operator, or a limit on memory, takes for 2.8 GiB.

**The fix (D120).** The bytes of a record are held in blocks of at most 1 MiB (`wal::Bytes`), never in one buffer. Every block but the last one has 1 MiB. The last one grows as a `Vec` does, up to 1 MiB, so a record of one small span asks for no more than before. Completed blocks are not copied (only the first block grows, up to 1 MiB, as a `Vec` does), blocks of one size can be used again, and a record holds at most one block more than its bytes. The 1 MiB bounds the blocks of the encoded bytes of a record only: the batch, the decoded values, the places of the spans and the list of blocks are other allocations, and two readers still take one buffer of the whole size: an open reads one whole record body (`read_files`), and a read-back one whole span (`ReadBack::once`). `Wal::append` writes block after block. **The bytes in the file are the bytes of before**: the same header, and the JSON that `serde_json` writes (`a_record_of_spans_is_coded_span_by_span`, `a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back`, `a_record_of_many_blocks_goes_through_the_log`). No change of the format, of the spool (the same record, D104), of an option or of the public API; no new dependency and no new feature of one. `Store::record`, `Store::submit` and `Front::append` did not need a change.

A span can now lie over the edge of two blocks. Its checksum is made from a mark of where the span starts (`Bytes::mark`, `crc_from`). The blocks of the product are larger than every record of the model test and of the crash test, so a test switch makes them small: `testing::RECORD_BLOCK` (`MAGPIE_TESTING_RECORD_BLOCK=<bytes>` for a whole process), since the review only in a build with the test feature `test-record-blocks` (see "After the review" at the end). Two seeds in five of the model test have blocks of 64 or 700 bytes (with the feature), and the crash test was run with blocks of 64 bytes.

**After the fix.** The same loads of `heavy`, the code of this change:

| `bench/magpie/run.sh heavy zstd9-b1048576`, `peak_rss_bytes` of the load | Before | After |
|---|---|---|
| a write log, the cut on (`CUT=1 MAGPIE_DURABILITY=os`) | 2,766 MiB | **889 MiB** |
| a write log, the switch off (`MAGPIE_DURABILITY=os`) | 2,841 MiB (the probed load; no run of `run.sh` before) | **957 MiB** |
| the spool (`CUT=1`, no log: the case of D110) | 2,720 to 2,778 MiB (F62, three rounds) | **899 MiB** |
| no record (the switch off, no log) | 837 to 850 MiB (F62) | not run again with `run.sh`; the probed load: 843 MiB before, 931 MiB after |

Every answer of the three runs was checked (22 of 22 each; `after/run-*.json`). And the probed loads again (`after/probe-*.txt`, `after/vmmap-*.txt`), before -> after:

| Case | Most counted Rust allocations | Largest footprint of a sample | Peak resident memory | `MALLOC_LARGE (empty)`, the largest sample, resident | Blocks grown to 1 MiB or more |
|---|---|---|---|---|---|
| no record | 256 -> 257 MiB | 346 -> 303 MiB | 843 -> 931 MiB | 19.5 -> 25.8 MiB | 145 -> 145 |
| a write log, the switch off | 300 -> 274 MiB | 2,431 -> 397 MiB | 2,841 -> 915 MiB | 2.0 GiB -> 28.7 MiB | 923 -> 272 |
| a write log, the cut on | 273 -> 260 MiB | 1,840 -> 246 MiB | 2,233 -> 1,137 MiB | 1.4 GiB -> 33.2 MiB | 930 -> 277 |
| the spool | 272 -> 257 MiB | 1,546 -> 358 MiB | 2,043 -> 890 MiB | 1.3 GiB -> 37.3 MiB | 930 -> 277 |

The blocks that the allocator keeps are down from 1.3 to 2.0 GiB to under 40 MiB, the same as with no record. The peaks of `run.sh` with a record (889 to 957 MiB) are now about the peak with no record (837 to 850 MiB in F62; 843 and 931 MiB in the two probed loads with no record, which do the same work before and after). One probed load is higher (1,137 MiB, a log and the cut on), and that is not the heap: at its sample with the most resident memory the footprint is 194 MiB of 1,136 MiB; the rest is pages of the files of the store that the process has mapped (`docs/agents/lessons.md`: the resident memory counts them). The 130 steps of growth that a record still adds (277 against 145) are one for each batch: the first block as it reaches 1 MiB.

**Checked** (the code of the commit; the machine was busy, so no time is taken from these runs): `cargo test --release -p magpiedb -- --test-threads=4`: 247 passed, 0 failed, 11 ignored; the same with `MAGPIE_TESTING_CUT_TEXTS=1`: 247, 0, 11; the same with `MAGPIE_TESTING_RECORD_BLOCK=64` (every log record of the suite in blocks of 64 bytes): 247, 0, 11. The unit tests of `wal.rs` in a debug build: 14 passed. `cargo test --release -p magpie-server`: 62 passed, 0 failed (9 tests of S3 skipped: no MinIO on this machine). `cargo check --workspace --all-targets`: 0 warnings. `bench/magpie/run.sh dev zstd9-b1048576` and `... live`, each with no log and with `MAGPIE_DURABILITY=os`: every answer right. `magpie-stress crash --n 20`, with `--durability os` and with `disk`, each with the blocks of the product and with `MAGPIE_TESTING_RECORD_BLOCK=64`: 4 runs, 80 kills, 0 answered writes lost (of 1,026, 971, 784 and 634). That the crash test has the small blocks was checked with a planted bug (the append writes only the first block of a record): with blocks of 64 bytes the crash test fails at its first kill, and with the blocks of the product it PASSES, because none of its records has two blocks (`crash-planted.txt`). After a change of this code, the run with small blocks is the one that counts.

**The tests**, each seen to fail:

- `tests/record_memory.rs` (a file of its own: it has an allocator that counts what the thread of the caller asks for). One `Store::write` of 100 spans of 130 KB, a record of 13 MB: with a write log, and with the spool, no block over 1 MiB is asked for, and the record asks for at most 3 MiB more than its bytes in all. It is a count, not a memory number of the process. **On the code of `0add860` it fails**: "a write with a log asked for a block of 15094656 bytes: the record of 13079533 bytes is not in blocks of 1 MiB".
- `wal.rs`: `the_bytes_of_a_record_are_in_blocks` (the sizes of the blocks, what a record holds, the checksum from every mark, with the block size of the product and with 64, 16 and 1 byte); `a_record_of_many_blocks_goes_through_the_log` (a record of 3 MB and records in blocks of 64 and 1,000 bytes: the bytes in the file, the place and the checksum of each span, the read-back by reference, the replay, the place of the next record); `no_record_follows_an_append_that_failed` also with small blocks.
- The model test (`testing::READ_BACK` is on for every store there: each pending span is read back by its reference and compared).

**Planted bugs** (`results/anu80/plant.py`, `results/planted-bugs-anu80.jsonl`): 14, each one or two edits of `wal.rs`, **all caught**. The fix taken out (a block with no size limit, which is the old buffer) fails `record_memory` and the unit tests. A block that starts empty and doubles fails `record_memory` only: by its count of all the bytes asked for. The bugs of a record in many blocks (a byte lost at an edge, the append of the first block only, the blocks in the wrong order, the place of the next record, the checksum over an edge, the header in the last block, the place of a span) fail the unit tests and both seeds of the model test that have small blocks. One bug, the length of the last block in the header, passed those two seeds and failed the unit test; the whole file `tests/model.rs` was then run on it by hand, and 7 of its tests fail (a crash copy has a write less). Bugs 1 to 3 ran the whole `model_small`; 4 to 14 ran two seeds of it, because the whole test took 4 minutes for each bug on the busy disk.

**The time: NOT TIMED YET.** `results/anu80/timed.sh <new> <old>` is the run for a quiet machine (old = `main` at `4adb084`): `small` and `heavy`, each with a write log and the switch off, and with the cut on and no log (the spool: the case of D110 that was 5.3% over); the load seconds and the peak memory of each round in one table. What was seen so far, **for the direction only** (a busy machine, other disk flushes; best of 9 to 11 runs of a row, and one row still differs by 10% and more from run to run):

- `Wal::encode` itself, the old code against the new, back to back (`encode-real.txt`: best of 11 runs, two rounds, with and without references). 150 MB of spans of `heavy` in records of 37 MB: old 55.7 to 59.7 ms, new 45.0 to 48.6 ms, about 0.8 of the time. 60 MB of spans of `small` in records of 1.5 MB: old 26.3 to 29.4 ms, new 27.6 to 29.8 ms, and one row of 37.0 ms. Records of ONE span: for `small` old 37.8 to 41.0 ms and new 40.3 to 43.7 ms (about 5% more: 60 ns for a record), for `heavy` old 50.0 to 54.2 ms and new 49.2 to 53.8 ms. So: a big record is faster to make, a record of small spans about the same, a record of one small span a little slower. The timed run must show what is left of each in a load.
- Why a big record is faster to make: the old buffer got its 37 MB in pages that the process had not touched, for each record again: about 2,300 to 2,900 page faults for each record of 37 MB, counted (`encode-bench-heavy-1000.txt`, the column of page faults: 9,267 to 11,473 for 4 records); a buffer at its size, and the blocks, are used again: 0 to 300 in the rows that give each record back before the next one is made. (The rows that keep every record of the round, to check its bytes against the old code, fault in pages for all of them: up to 1,885.)
- A copy of the new code in the scratch bench was once clearly SLOWER than the old code, in one build, in four data cases (its output was not kept: no number of it here). The next builds of the same copy, and `Wal::encode` itself, did not show it again, and the page faults of the copy were 0. The cause was not found. It is one more reason why only the timed run can say what the change does to a load.

**Measured and NOT built** (the scratch bench, copies of the code, for the direction only; `encode-bench-*.txt`):

| Candidate | `heavy`, records of 37 MB | `small`, records of 1.5 MB | What was done |
|---|---|---|---|
| The buffer at its size at once | 0.74 of the time of the old code with no references, 0.98 with | 0.96 and 0.97 | not built as it is: the size is not known before the JSON is made. The blocks give the same (0.75 and 0.82; 1.06 for `small`) with no size to know (D120) |
| One checksum pass in place of two (`crc32fast::Hasher::combine`) | 0.87 to 1.05 of the time with two passes; a whole pass is 2.0 ms of 48 to 64 ms | 1.04 to 1.21: slower | NOT built (D121) |
| A search of 8 bytes at a time for the bytes of a text that need an escape, the same bytes out (checked against `serde_json` for every text of the run) | the texts of the records: 44.8 ms with `serde_json`, 14.5 ms: 3.1 times faster; about 60% of the making of a record | 16.6 ms against 7.8 ms: 2.1 times; about 30% | NOT built: it needs a hand-written copy of how a `Span` is written. OPEN, for Anurag (D122) |

For records of ONE span (`encode-bench-*-1.txt`) the copy of the blocks is 1.07 to 1.10 of the time of the old code, and a buffer at its size 0.71 to 0.97 (why the blocks cost more there was not looked into). `Wal::encode` itself was about 1.05 for one span of `small` and the same for one span of `heavy` (above).

The third row in words: `serde_json` looks at one byte of a text at a time. In `heavy` one byte in 7,689 needs an escape, in `small` one in 324, so nearly all of that work finds nothing. But `serde_json` gives no place to put another search in: the faster way is a second writer of the format of the log, whose bytes must be the bytes of `serde_json` for every span that can exist. F62 has what two readers of one format cost. What it could give a load: in the sample of F62 the `serde_json` part of a record was 525 ms of 18.7 s of the load of `heavy`, about 3%; two thirds of that is about 2% of the load.

**Limits.** One machine, macOS only; Linux not measured. The machine was busy: no time here is a result. Each memory number is one run (before the fix, the peak of the spool was 2,043 MiB in the probed load and 2,720 to 2,778 MiB in the three rounds of F62). The cause is proven by what the allocator does (kept blocks, the switch that turns them off, the buffer alone); why it keeps the blocks of a chain away from the next chain was not looked into. `real-*` data sets were not loaded.

### F64, after the review (2026-12-02): "merge after small fixes", no finding of lost data; four small fixes, each seen to fail first

The review (Codex Astra, `0add860..b031a00`) compared the bytes of the old and the new encoder in 352 cases (every kind of record, block sizes from 1 byte to 1 MiB, references on and off): the same files, byte for byte. It cut a file at 153 places and let the OS stop an append after whole blocks: only whole records came back. Its four findings:

1. **The size of the blocks could be set in an ordinary build.** `testing::RECORD_BLOCK` and MAGPIE_TESTING_RECORD_BLOCK worked in every build of the library. Now only in a build with the test feature `test-record-blocks` (and in the unit tests of the crate): `testing::record_block` gives 0 (the size of the product) else, and no variable is read. The feature has a mark in the built file, and `.github/release-check.sh` refuses a manifest that turns it on and a file with the mark, as for `pieces-default`. Seen to fail first: `tests/record_memory.rs` `the_block_size_is_set_only_in_a_build_with_the_test_feature` (a 13 MB record with the size set to 64, by the switch and by the variable in a child process): "an ordinary build, testing::RECORD_BLOCK.set(64): 0 blocks of 1 MiB for a record of 13079533 bytes". After: it passes in an ordinary build (blocks of 1 MiB) and with the feature (blocks of 64 bytes). The manifest check of before passed a manifest that turned the feature on; the new one refuses it; a stress binary built with the feature is refused, the ordinary one is not. The crash test with the feature and 64-byte blocks: 0 of 873 answered writes lost; with a planted bug (the append writes the first block only) it fails; in an ordinary build with the variable the same bug passes, because the variable does nothing there. The other test switches of the crate (`CUT_TEXTS`, `SCAN_SEARCH` and more) still read their variables in every build: ANU-81.
2. **The timed script computed ratios from failed runs.** `results/anu80/timed.sh` now fails closed: a new folder for each run, the first load that does not exit 0 stops the run, and `report.py` prints a table only when every planned load ended with 0 and every answer of the 22 queries is ok. `results/anu80/timed-check.sh` proves it with a stub `cargo` and fake checkouts (no load, no build): the script of before gave a table and exit 0 for a failed load, a late failed load and a wrong answer; the new one stops or refuses in each, and gives the table for a clean run.
3. **Wording.** This section and `crates/core/docs/agent-storage.md` and the comment of `wal::Bytes` now say "counted Rust allocations" (the counter does not see stacks, mapped files, the slack of the allocator, or the old block during a moving `realloc`), "most of the excess", the tested workload (loads of `heavy`, batches of 1,000 spans of 37 KB, macOS), and "completed blocks are not copied" (the first block still grows). The 1 MiB bounds the encoded bytes of a record only.
4. **`testing::FAIL_APPEND` failed inside the first block**, and its comment said "half of the record". It now writes every block but the last, then half of the last, so a test sees an append fail after whole blocks; the comment says so. Seen to fail first: the test of a failed append now checks that what was left is the start of its record, and with small blocks more than one block of it: "blocks of 64: the append failed after 32 bytes, inside its first block". After: passes with blocks of 1 MiB, 64 and 100 bytes; the other files that use the hook (`tests/references.rs`, `tests/depth.rs`) pass as before (a record of one block fails as before).

Planted bugs: two more (15: the gate of the feature taken out; 16: the hook of before), and the model seeds of the planted-bug script now run with the feature. All 16 planted again on `066be7c` (`results/planted-bugs-anu80.jsonl`): all caught; 15 by `tests/record_memory.rs`, 16 by the unit tests; the code put back passes.

**Checked after the fixes** (`ccdb377`, a clean tree; the machine was busy, no time taken): `cargo test --release -p magpiedb -- --test-threads=4`: 248 passed, 0 failed, 11 ignored; the same with `--features test-record-blocks` and `MAGPIE_TESTING_RECORD_BLOCK=64`: 248, 0, 11; `cargo test --release -p magpie-server`: 62 passed, 0 failed (9 tests of S3 skipped: no MinIO); `cargo check --workspace --all-targets`: 0 warnings; `bench/magpie/run.sh dev zstd9-b1048576`: 22 of 22 answers right, `... live`: 12 of 12. Not run here: the self-test of `release-check.sh` (three release builds of the Node binding; its CI job runs it), the crash test with `--durability disk`, the Node and Python packages.

**The timed run (2026-12-02, after the merge; `results/anu80/timed/`: `plan.txt`, `run.log`, `table.md` and the 32 result files).** `results/anu80/timed.sh` on the branch at `f72eb36` (the code that `main` has since `5cb7676`) against `main` at `4adb084` (before 3a-1), one machine, AC power, no build, no test and no other agent during the run (each START line has `builds=0`); `small` 5 rounds and `heavy` 3 rounds, old and new back to back in each round; all 32 planned loads ended with 0 and every one of the 22 answers was right in each (the script's report prints a table only then). The median of the ratios new/old over the rounds, with the best and the worst:

| Data set | Case | Rounds | New / old, load seconds | New / old, peak memory |
|---|---|---|---|---|
| `small` | the switch off, with a write log (`MAGPIE_DURABILITY=os`) | 5 | 0.994 (0.934 to 1.026) | 0.987 (0.977 to 0.997) |
| `small` | the cut on, no write log (new: the spool) | 5 | 1.015 (1.004 to 1.059) | 0.979 (0.971 to 0.985) |
| `heavy` | the switch off, with a write log | 3 | 0.963 (0.926 to 0.979) | **0.318** (0.314 to 0.321): 2,743 to 2,822 MiB old, 871 to 905 MiB new |
| `heavy` | the cut on, no write log | 3 | **1.026** (1.021 to 1.076) | 1.035 (1.034 to 1.086): 800 to 811 MiB old, 828 to 869 MiB new |

**What is decided.** The case of D110 (`heavy` with the cut on and no log, 1.053 in F62, over the rule of 5%) is now 1.026 by the median: under the rule, **D110 is closed**. Its worst round is 1.076. A store with a write log now loads `heavy` with a third of the peak memory of `4adb084` and is not slower. D122 (a faster writer of the texts that need an escape, about 2% of the load of `heavy`) is not needed for the rule: not built. Limits: one machine, one session; `small` 5 and `heavy` 3 rounds; "the cut on" is the test switch of that time (since change 3b-2 the option `pieces`, which this run did not time); peak memory is the bench's `peak_rss_bytes`.

## F65. Very deep JSON at the doors of the server and the packages (ANU-79): the stack of each thread; a debug build of the server and of the Node package stopped; one door for every text

**Status: BUILT and TESTED.** Date: 2026-12-02. Base: `main` at `0add860`. One machine (macOS 26.5.2, Apple silicon). No number here is a time. Raw output: `results/anu79-deep-json/`.

**The question.** The engine refuses a span or a filter that is too deep (D107), but the server and the packages READ the JSON text into typed values first, with the reader of `serde_json`, on the thread that has the request or the call. That reader calls itself for each level of the text, up to 128, and 127 levels of `not` of a trace filter took more than 2 MiB and at most 3 MiB of stack in a debug build, more than 512 KiB and at most 1 MiB in a release build (F62, `results/anu72-step3/replay-stack-probe.txt`). A stack overflow ends the process. Nobody had tried the real threads.

**The threads and their stacks** (read in the code of the versions in `Cargo.lock`; the Python numbers measured with `pthread_get_stacksize_np`).

| door | where the JSON is read | thread | stack |
|---|---|---|---|
| server, every HTTP route with a body (`api.rs` `parse`, `delete_traces`) | in the async handler | a tokio worker of `#[tokio::main]` (`main.rs`) | 2 MiB: tokio 1.54.1 sets no stack when `thread_stack_size` is not called, and its docs say "the default stack size for spawned threads is 2 MiB" (`runtime/builder.rs`) |
| server, OTLP/HTTP JSON and protobuf (`lib.rs` `otlp_http`) | in `Server::blocking` | a tokio blocking thread (`spawn_blocking`) | 2 MiB (the same builder value, `blocking/pool.rs`) |
| server, OTLP/gRPC | tonic decodes the body before the service runs | a tokio worker | 2 MiB. prost stops at 100 levels of its own (`RECURSION_LIMIT`, prost 0.14.6 `lib.rs`; a list in a list is two) |
| `magpie-server import` | the lines are read in `spawn_blocking` (`main.rs` `import_cmd`) | a tokio blocking thread | 2 MiB |
| Node, every call (`call`, `export`, `open`) | `blocking` = `napi::bindgen_prelude::spawn_blocking` | a blocking thread of the tokio runtime of napi-rs | 2 MiB: napi 3.16.3 `create_runtime` builds `Builder::new_multi_thread()` with no stack size |
| Python, every call | `Python::detach` runs the closure on the SAME thread (pyo3 0.30.1 `marker.rs`) | the thread of the Python caller | main thread 8,176 KiB; a `threading.Thread` 16,396 KiB (Python 3.10.13 on macOS, measured). A caller can make a thread with less (`threading.stack_size`) |

**What happened before** (the new tests on the code of `main`; `results/anu79-deep-json/before.txt`). Each input at 127, 128, 129, 5,000 and 200,000 levels: `not`, `and`, `or`, a list in a value of `attributes`, for span filters and trace filters (`anySpan`, `root`); lists in `attributes` and `events` of a span and in the value of a score; lists as the whole text; for OTLP, `arrayValue` and `kvlistValue` in JSON and in protobuf, and a message text (`gen_ai.input.messages`) that is JSON 127 to 200,000 levels deep, and texts in texts (12 layers of 100 levels).

| door | release | debug |
|---|---|---|
| server, `/v1/traces/find`, `/v1/traces/delete`, `/v1/scores/aggregate` with a trace filter of `not` | 400 | **the server STOPPED** (SIGABRT, stack overflow) at 127, 128, 129, 5,000 and 200,000 levels: 15 requests, each ended the process (at 200,000 too: the reader goes to 128 levels before it stops) |
| server, every other route and kind | 400 | 400 |
| server, OTLP/HTTP JSON and protobuf | 400 (the message texts: 200 or 400) | the same |
| server, OTLP/gRPC | INTERNAL "recursion limit reached" | the same |
| `import`, the three formats | the line is skipped, the next line is imported | the same |
| Node, every call | an error | **the Node process STOPPED** (exit 132, a signal) at `findTraces` with 127 levels of `not` |
| Python, main thread and a default thread | an error | an error |

So in a release build no door stopped on these threads; the margin was the 2 MiB of a tokio thread against at most 1 MiB. A debug build of the server or of the Node package, or a release build on a thread with less than 1 MiB (a Python thread that the caller made small, another runtime that embeds `Server`), stopped.

**Why the expected fix alone is not enough.** The brief expected a count of the levels of the text, and a refusal of a text deeper than the reader's own limit. That stops a text of 200,000 levels before the reader runs, but the stops above are at 127 levels: UNDER the limit of the reader. A lower limit on the text does not fit either: a valid request can be about 66 levels of JSON (a filter of 32 levels of `and` is 64, with the body around it; a span with `attributes` of 64 levels is 66 in the list of a `write`), and 66 levels of `not` of a trace filter need up to 1.6 MiB in a debug build (24 KiB a level), which is no margin on 2 MiB. So the reader must not need the caller's stack.

**The fix: one door, `magpiedb::internals::read_json` (`json.rs` `read`; D130).** (1) A loop over the bytes counts the levels of the text (a text in quotes and its escapes are passed over). (2) A text whose 128th level opens, where the reader would stop, is the reader's error at once: "recursion limit exceeded at line L column C" (the column of that `[` or `{`; the reader's own message says the same words). (3) A text of at most 16 levels is read on the caller's thread (`INLINE_DEPTH`): 16 levels of the worst kind take at most 384 KiB in a debug build. (4) A deeper text is read by the same reader of `serde_json` on a thread of its own with a stack of 16 MiB (`TEXT_STACK`, the number of `REPLAY_STACK` of the write log, D108), and the caller waits for it. No new reader, no new limit: the reader reads what it read before and refuses what it refused before (`a_deep_text_is_read_as_the_reader_reads_it_on_a_small_stack` compares the two for 1 to 140 levels, 5,000 and 200,000, in five types). Every typed read of a text from outside goes through it: the server's `parse` (all routes) and `delete_traces`, the OTLP/JSON body, the `magpie` and `otlp` lines of an import, the `parse` of both packages (every call, `export`, `open`), and `internals::items` (the spans and scores of `write`, `upsert`, `writeScores`). The cost: one pass over the bytes per text, and one thread for a text deeper than 16 levels (a real query has 2 to 5).

**After the fix** (the same tests): every door, both builds, every depth: an error answer and the next request answered; no stop. Server `deep.rs` 4 of 4 in release and in debug; Node `deep.test.mjs` 2 of 2 on a release and on a debug addon; Python `test_deep.py` 3 of 3 on a release and on a debug build. Core `tests/door.rs` 4 of 4 in both builds: a deep text on a caller's thread of 512 KiB (with the door off, the release test process stopped: planted, `before.txt`).

**Suites after the fix** (each log read; nothing timed): `cargo test --release -p magpiedb -- --test-threads=4` 248 passed, 0 failed, 11 ignored; `cargo test --release -p magpie-server` 66 passed, 0 failed (S3: 9 skipped, no MinIO binary); debug: `magpiedb --test door` 4 of 4, `--test depth` 12 of 12, `magpie-server --test deep` 4 of 4; Node `npm ci && npm run build && npm test` 281 of 281; Python (release) 27 of 27; `cargo check --workspace --all-targets` 0 warnings.

**OTLP values that nest.** prost stops at 100 levels of its own (an `AnyValue` with a list is two, so about 50 lists) with "recursion limit reached"; over HTTP that is a 400, over gRPC tonic-prost answers INTERNAL (`tonic-prost` 0.14.9 `codec.rs`, `from_decode_error`), before the service runs; an OTLP exporter does not send INTERNAL again. OTLP/JSON: a list in a list is three levels of JSON, so the reader of JSON stops at about 42. Neither stopped a process in either build. The GenAI mapping reads a message string as JSON with the plain reader (`genai.rs` `parse_json`) and writes it as text by a function that calls itself (`write_text`); 127 levels and 12 layers of texts in texts did not stop the server in either build.

**`SpanDocs::doc`** (the hidden helper of the bench) now asks the depth rule first, as `Store::add` does, and lets a refused span go level by level: a span 65 levels deep was made into a document before (`span_docs_asks_the_depth_rule`, seen to fail), and 200,000 levels are an error on a stack of 192 KiB.

**Not tested, limits.** One machine, macOS. Linux threads (glibc, musl) not measured: a Python thread on Linux takes its stack from the system. A Python thread with a stack that the caller set small was not tested: a text of up to 16 levels and the store call itself still run on it. The JSON readers of configuration files (`--prices`, `--mask`, `--keys-file`) and of the S3 bucket (manifests, notes) were not changed: their texts come from the operator or the bucket, not from a caller (D131). The protobuf of OTLP is limited by prost, not by the door. A text that is wrong before its 128th level (a bad byte, then 128 brackets) now gets the depth as its reason, where the reader named the first bad byte: an error either way.

**After the review (2026-12-02, another model, read-only): "merge", nothing to fix now.** Four points for the backlog (ANU-81), and one correction of the words above:

- **"No limit changed" is too wide.** The count of levels is the count of every `[` and `{`. The reader of `serde_json` does not count the levels of a value that it skips (a field that the type does not have, in a type that takes unknown fields: the OTLP request). So a text with 128 levels inside an UNKNOWN field was read before and is an error now. No span and no filter of a client is such a text.
- The door is not the only reader: the texts inside a field (the GenAI message strings of OTLP, the JSON columns of a LangSmith line), the cursor of a list, and the plain reader for the text of an error still read on the thread of their caller, with the limit of the reader (128 levels).
- A text of 17 to 127 levels starts one thread, and the tokio worker waits for it. Not measured under load.
- Most of the new tests of the server and the packages start at 127 levels, where the count alone refuses: they do not show that a text of 17 to 127 levels goes to the thread at each door. `crates/core/tests/door.rs` shows it for the shared reader.

**Not timed.** The door adds one pass over the bytes of every JSON text from outside. Its cost on a write through the server or a package is not measured; it is on the list of the next timed run (ANU-63). The tests of this section ran on the helper's branch (`7f26d29`); the merge changed no file of `crates/` or `bindings/`.


## F66. Gate T: one copy order for every answer that takes one of several copies of a span id (no format change)

**Status: BUILT and TESTED.** Date: 2026-12-02. Base: `main` at `6edabd0`, branch `t3/gate-t-copy-order`. One machine (macOS 26.5.2, Apple silicon). No number here is a time: nothing was timed (the machine was busy with other helpers; the timed run against `main` is the main session's). Schema 11 stays: no column, no stored value, no payload field. Design: `docs/DESIGN-UPGRADE.md` A2 and gate T, with the brief's three decisions (D142, D144, a short list of tests). Decisions: D140 to D144.

**The question.** `write` does not look for an older version: a span id written twice is stored twice, and the copies can differ. Some answers took a copy by the order of arrival in memory or by the order of the documents in the index, so a merge, a purge, a reopen with an empty cache, the rewrite of an hour (pieces) or a rebuild (an upgrade) could change them. Two reviews found it (finding 2 of the review of the design; "Fix now" of the review of change 3a-2).

**What each pick did before, and does now.**

| pick | before (`main` at `6edabd0`) | now |
|---|---|---|
| the summary: root (name, user, session), user, session, the span of each preview, on an equal key (copies with one start) | the copy that came first: arrival order for a trace in the writer's cache, segment and document order for a trace read again from the index | the least by the copy order (D140, D141), worked out in `Running::summary` only for a pick that counted more than one span |
| the text of an old source at a commit | the first live document with that span id and start that has the text: can be another copy (another root flag, another end, or a tie) | the copy named by start, root flag and end (`Of::One`); for tied copies, every copy with that start, held to the fact part, the least kept texts (`Of::Tied`) |
| the long preview of a list (`preview_chars` above 200) | the first live document with that span id that has the text: any copy, any start | the first one if its text starts with the kept preview; else every copy, the least by the copy order of those that do; none: an error (D142) |
| `get_span` | the latest start; of copies with that start, the highest address | the latest start; of those, the least by the copy order |
| `get_trace` | by (start, span id); copies with one key in document order | then by the copy order |
| `trace_spans`, `search_query` (pages) | every copy; among one key, an order that could change from page to page: one copy twice, the other never | every copy; the copies of a key by the copy order of their stored values, on every page (D143; after the review, below) |
| `export`, `import` | no promised order among one start | not changed (D144) |

**The code** (commits on `t3/gate-t-copy-order`): `trace.rs` (`fact_cmp`, `kept_texts`, `copy_cmp`, `Tie`, `Took`, `tie`, `Running::summary(copies)`, `Source` with the root flag and the end), `store.rs` (`Facts::copies`, the `Want` of the commit's read, `testing::COPY_TIES`, the words of `write`), `query.rs` (`Of`, `find_copies`, `stored_texts`, `trace_texts`, `get_trace`, the tie of `TopByTime::finish`), `export.rs` (`get_span`, `exact_span`, `stored_fact`, `least_copy`). The references: `copy_cmp` in `tests/model.rs`, `stress/src/main.rs`, `tests/previews.rs`; the package READMEs ("copies").

**Where the code is not as the design said** (the code is right): rule 2 is worked out when the summary is made, not in `Least::add` (a `Least` that kept the fact part of its winner would copy it at every take, and a pick takes often); a `Source` names its copy by its root flag and end too (the design missed the case of copies with one start and another root flag or end, which are alone on the key of one pick and not of another); rule 1 is "starts with" first (decision 1); rule 3 found the order of copies on the pages of a list (D143).

**The tests, and how each failed on the code before** (the same test files run on a checkout of `6edabd0`, the error test with `summary()` for `summary(copies)`, the counter `COPY_TIES` taken out; twice: the first tests, and the final ones; `results/gate-t/before.txt`):

| test | on `6edabd0` |
|---|---|
| `copies.rs` `the_two_previews_take_the_same_copy` | FAILED: with A written second, the long preview was B while the kept one was A |
| `copies.rs` `copies_with_one_start_and_two_texts` (cases (a), (b), and (c): texts equal in their first 200 bytes) | FAILED: case (a), B first in one commit: the summary kept B (the copy that came first) |
| `copies.rs` `a_summary_read_again_from_the_index_is_the_same` | FAILED: session sA but the long preview of the other copy |
| `copies.rs` `copies_with_another_root_flag_or_end` (not in the design's list: it tests the copy named by root flag and end, D141) | FAILED: case (ii), the output preview was the text that the writer kept of the root, not that of the span that ended last |
| `copies.rs` `get_span_and_get_trace_order_copies` | FAILED: `get_span` was not the first copy of `get_trace` |
| `export.rs` `no_copy_starts_with_the_kept_preview_is_an_error` | FAILED: the list answered (with the text of the only copy) |
| `copies.rs` `a_merge_between_two_reads_changes_no_answer` | passed: its purge did not change the answers of `main`. It catches planted bugs (below) |
| `copies.rs` `a_store_with_no_copies_reads_what_it_read` | passed with the same counts: it is the proof that the normal case reads what it read |
| the model's kind "copies with other content" | (new generator: the planted bugs below) |

**The normal case reads what it read** (`a_store_with_no_copies_reads_what_it_read`, 60 traces with no copies, the commit with nothing in the cache): stored spans read at the commit for the previews 80, a page of 50 with previews of 200 characters [0 stored spans, 50 summaries], of 201 characters [67, 50]. The same three counts on `6edabd0`. These are counts of stored-document reads, not of all work: the review of gate T counted more allocation calls on a store with no copies (60 unique one-span traces, after a warm pass; calls, not bytes or times): `get_span` 60 to 61, `get_trace` 26 to 27, a page of 50 traces with previews of 200 characters 1,021 to 1,021, of 201 characters 4,043 to 4,251 (and 27,516 more bytes asked in all). Not timed. `testing::COPY_TIES` [0, 0]: no pick met copies, no long preview looked at another copy. What the normal case does more, by reading the code (not timed): a take of the root, input and output picks copies a root flag and an end into the `Least` (no compare); the commit's read of an old text reads the root flag and the end of the one document it finds (two column values); a long preview keeps its kept preview as a `String` and compares at most 200 characters of the text it read; a `Source` of the writer's cache is 24 bytes larger (two per cached trace); `get_trace` and the page sort run their tie-break closure only on a tie; since the fix of the review (below), the list collector compares (rank, id, id2) of a row that pushes another out of a full heap with the new worst one (three integers, no read).

**The model test** (`model_small` alone, one run on the final generator, 2026-12-02): copies with other content written: 30 with one start and another fact part, 28 with one start and other texts, 19 with another start; the store met them in 283 picks of a summary and 42 long previews that looked at every copy. Floor 12 for each of the five (`OTHER_COPIES_FLOOR`). The count of long previews that met another copy depends on which copy lies first in the index: with fewer long texts it was 11 to 18 in three runs, so the generator makes most tagged texts longer than 200 characters (then 37, 37, 42). The whole model file passed: 20 tests (all 20 in one process: 174, 165 and 143 copies; 1,713 picks, 150 long previews), and again on the final commit, plain and with `MAGPIE_TESTING_CUT_TEXTS=1`. The cursor walk with writes makes no such copies (`Gen::copies`): a page of copies with one key cannot be checked exactly (D143); `check_state` checks them as a multiset.

**Planted bugs** (`results/planted-bugs-gate-t.jsonl`, `results/gate-t/plant.py`; the runs `unit`, `copies`, `previews`, `model_small`): 16 bugs: the list of gate T minus what the brief's decisions removed, plus the bugs of the code that was built. First round (on `dfbfe34`): 14 caught; 3 (the read of tied copies not held to the fact part) and 12 (a cost compared through a float) NOT caught. Each showed a gap of the tests: the model made no copies that differ in both the fact part and the texts with the fact-least copy having the larger text, and the cost chosen for `copies_with_one_start_and_two_texts` came back through a float (my search for such a cost rounded with `+ 0.5` in a float: wrong at 2^52). The tests were made sharp (`98f33ae`) and bugs 3 and 12 ran again: both caught, by `copies`. All 16 are caught; the code put back passed after each round. The rows say which commit each bug ran on.

| n | bug | caught by |
|---|---|---|
| 1 | the branch for an equal key keeps the first that came (the code of today) | `unit`, `copies`, `model_small` |
| 2 | the fact part has `tags` in it (before the kept texts) | `model_small` |
| 3 | the read of tied copies at a commit does not compare the fact part (a copy read from the index is not held to the fact part of the one the summary took) | `copies` (round 2; NOT caught in round 1) |
| 4 | a full tie takes the first copy, not the least kept texts (in the summary) | `copies` |
| 5 | a full tie takes the first copy, not the least kept texts (in the read at a commit) | `copies`, `model_small` |
| 6 | the read of tied copies at a commit takes the first live document with that start (the code of today) | `copies`, `model_small` |
| 7 | the long preview takes the first live match (the code of today) | `unit`, `copies`, `model_small` |
| 8 | "starts with" on the first 200 BYTES | `copies` |
| 9 | no copy starts with the kept preview: the kept preview with no error | `unit` |
| 10 | get_span takes the highest address of the copies with the latest start (the code of today) | `copies`, `model_small` |
| 11 | get_trace keeps the order of the documents (the code of today) | `copies`, `model_small` |
| 12 | a cost is compared through a float (the fact of a stored copy from `from_doc`, not the stored whole nano-dollars) | `copies` (round 2; NOT caught in round 1) |
| 13 | the text of the last commit is taken again for a copy with the same span id and start alone (no root flag, no end) | `copies` |
| 14 | the read at a commit finds the copy by span id and start alone (no root flag, no end) | `copies` |
| 15 | copies with one key come in another order on each page of a list (no tie by the place of the document) | `model_small` |
| 16 | the copy order puts a value that is not set after a value (`ended_at` compared as a number with None last) | `previews` |

**Suites** (on `9d82405`, in a second checkout of the branch with its own build folder; every later commit changed only tests, and those test files were run again on the final commit). `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 21 test files, 255 passed, 0 failed; the same with `MAGPIE_TESTING_CUT_TEXTS=1`: 255 passed, 0 failed. `cargo test --release -p magpie-server`: 66 passed, 0 failed. `bench/magpie/run.sh dev zstd9-b1048576`: 22 checks `ok=true`, 0 wrong; `... live`: 12 `ok=true` (the times of these runs are not results: the machine was busy). `magpie-stress crash --durability os --n 20`: pass, 20 kills, 0 of 137 acknowledged writes lost. Node: 281 tests, 281 pass. Python: 27 tests, OK. On the final commit (`98f33ae`): `tests/copies.rs` 7 passed plain and with cut texts; `tests/model.rs`, `tests/previews.rs` and `tests/copies.rs` of `dfbfe34` 38 passed plain and with cut texts; the unit tests 74 passed.

**Limits.** One machine. Nothing timed. The model makes copies of three forms only (a name of its own, other texts and tags, another start); it makes no copies that only the line of `export` orders (it asserts that), so part 3 of the order is tested by `get_span_and_get_trace_order_copies` alone. The limit of D142 (texts equal in 200 characters that differ after) is tested only for "the long preview starts with the kept one". The reproducer of the pieces review (`testing::DIRTY`) is not here. Backlog lines: `docs/DESIGN-UPGRADE.md` "Not covered, backlog (ANU-81)".

### F66, after the merge of change 3a-2 (`main` at `885fe80`, 2026-12-02): the long preview after a rebuild

`main` was merged into the branch (one conflict, `tests/model.rs`: the generator of copies with other content next to the control store of `apply_random_op`; both kept, a copy goes to both stores).

- `a_long_preview_takes_the_same_copy_after_a_rebuild` (`tests/rebuild.rs`, ANU-82, D118) was ignored on `main`. On the merged code it passes as it is: no change of its assertion. Its `#[ignore]` is gone.
- `the_reproducer_of_the_pieces_review` (`tests/rebuild.rs`, with `testing::DIRTY`): the steps of the review of 3a-2 (`upsert` the child o at 20 and the root s at 10 with text A; `write` a second root s at one hour and 10 with text B and ten children; commit; the hook on, o written again, so hour 0 is rebuilt: `rebuild_counts` [1, 1, 1]). The previews of 200 and 201 characters are the start of A before the rebuild, after it, after a reopen and after `purge_deleted`, in the store with the rebuild and in the control store, with the cut off and on; the documents of the two stores are the same at the end. Not run on the code of `885fe80` itself: with the long preview of `main` planted (planted bug 7, "the first live match"), both tests fail: after the rebuild the preview of 201 characters is B (`w0bbb w1bbb ...`) while the kept one is A. With gate T both pass.
- The suites on the merged branch (`3a981bb`): `cargo test --release -p magpiedb -- --test-threads=4`: 22 test files, 274 passed, 0 failed (11 ignored, none of them in `tests/rebuild.rs`); the same with `MAGPIE_TESTING_CUT_TEXTS=1`: 274 passed, 0 failed. In both: `tests/copies.rs` 7, `tests/rebuild.rs` 16, `tests/model.rs` 21 (with `model_rebuild` of 3a-2, which now meets copies with other content too). `cargo check --workspace --all-targets`: no warning.

### F66, after the review of gate T (Codex Astra, 2026-12-02, `6edabd0..4cc0a12`): "do not merge", one finding to fix now

**The finding (P1).** D143 as first built ordered the copies of one key in a list by their places in the index (segment, then the later document first), and a cursor skips a count of them. A background merge moves the documents with no new commit, and a read-only store adopts the merge at `refresh`. The review's reproducer (`/tmp/magpie-gate-t-probes/natural_merge_pages.rs`): copies A and B of span s, unrelated spans in eight small commits, the normal merge held by `testing::HOLD_MERGE_END`, a read-only store reads page 1 of `trace_spans` (A), the merge publishes (same commit payload: `wal_seq` 8), `refresh`, page 2 with the cursor: A again, B never. With B under another span id the pages were right.

**The test, first.** `tests/copies.rs` `pages_of_one_commit_survive_a_merge`, the review's steps through the public calls, for `trace_spans` (the names) and `search_query` (a preview of one character); it waits for the merge to save the span index's `meta.json` and checks that the commit payload did not change. On the code before the fix (`897a334`), run twice: both lists gave pages A, A (`results/gate-t/merge-pages-before.txt`).

**The fix** (`bb30be1`). The copies of a key are ordered by the copy order of their stored values (D140: fields, first 200 characters, export line; `export::order_copies`, each key made once), never by their places: in the choice of candidates (a segment's collector keeps every copy of its worst row, `TopByTimeSeg::ties`, where it chose one by document) and in the skip of a cursor alike (`finish` orders a run of one key before the page is cut). `trace_spans` and `search_query` share the collector. A key with one row does no copy-order work: the sort sees a tie itself. What the no-copy path does more: when a row pushes another out of a full heap, one compare of (rank, id, id2) of the row pushed out with the new worst (three integers, no read). Not timed.

**After the fix.** `pages_of_one_commit_survive_a_merge` passes (both lists: A, then B). The model now checks copies in lists exactly (by the copy order, not as a multiset), and its cursor walk with writes makes copies with other content again: both pass. Planted bugs of the new code (round 3 and 4, `results/planted-bugs-gate-t.jsonl`): 15 (copies of a key by their places, not by the copy order: caught by `model_small`), 17 (a segment keeps one copy of its worst row, chosen by document: caught by `model_small`), 18 (a copy that a better row pushes out of a full heap is lost: NOT caught in round 3; a test made for it, `a_page_ends_inside_the_copies_of_one_key`, where the page must end with the least copy A: with the bug planted the pages were R, S, B and B, C, A never given; round 4: caught by `copies`; the code put back passed after each round).

**Also narrowed** (the review's second point): "the normal case does no more work" is now "reads what it read" with the allocation counts that the review counted (above). The k(k+1)/2 keys of `get_trace` for a run of k copies: backlog (ANU-81, the design's list).

**Suites after the fix.** On `4e18227` (the fix, the model change and the plant list), in a second checkout with its own build folder: `cargo check --workspace --all-targets` 0 warnings; `cargo test --release -p magpiedb -- --test-threads=4` 22 test files, 275 passed, 0 failed; the same with `MAGPIE_TESTING_CUT_TEXTS=1` 275 passed, 0 failed; `cargo test --release -p magpie-server` 66 passed, 0 failed; `bench/magpie/run.sh dev zstd9-b1048576` 22 checks `ok=true`, `... live` 12 `ok=true` (times not results: a busy machine). On `a41a57b` (one more test after it): `tests/copies.rs` 9, `tests/rebuild.rs` 16, `tests/model.rs` 21 passed, plain and with the cut.

**After the merge of `main` at `5cb7676`** (ANU-70, ANU-80; merge commit `7db5e3e`, one conflict: two lessons at the end of `docs/agents/lessons.md`, both kept). `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 23 test files, 280 passed, 0 failed (11 ignored); with `MAGPIE_TESTING_CUT_TEXTS=1`: 280 passed, 0 failed; `MAGPIE_TESTING_RECORD_BLOCK=64 cargo test --release -p magpiedb --features test-record-blocks`: 280 passed, 0 failed. `cargo test --release -p magpie-server`: 66 passed, 0 failed. `bench/magpie/run.sh dev zstd9-b1048576`: 22 checks `ok=true`; `... live`: 12 `ok=true` (times not results: a busy machine).

## F67. Pieces, build step 3, change 3b-1: reads through owners, against documents laid out by hand; the scan search over spans with a pointer, one batch at a time for a store

**Status: BUILT, TESTED and COUNTED. Not timed** (the timed runs are for the main session, on a quiet machine). Date: 2026-12-02. Base: `main` at `faac355` (gate T and the purge test with stored pieces). Branch `t3/55d1deb8`. Design: `docs/DESIGN-PIECES.md` version 7, 5.1 to 5.3, 6.6, 6.7 points 5 to 7, "Change 3b-1". Decisions D150 to D157. One machine (macOS, Apple silicon, AC power).

**In plain words.** With pointers, a span keeps only the new pieces of its text; for a piece that an earlier span of its trace and hour already holds, it keeps the number of that piece. Every read must then put the whole text together from those other spans (the "owners"). This change builds that reader, and the search for such spans, BEFORE any writer of the product makes a pointer: the tests make the documents with pointers by hand, and every read is compared with a store that got the same spans with whole texts.

**No format change.** `SCHEMA_VERSION` stays 11. No product path writes a pointer: the only writer of pointers is the writer by hand of the tests, behind a new test feature (below). A store with no pieces reads and searches as before.

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The resolver of owners | `crates/core/src/owners.rs` (`Texts`, `Recipes`) | A text has a pointer when its recipe is not its own run (D150). The other numbers of its recipe are pieces of live spans of its trace that start in its hour: the map of their own runs is made from columns once for a resolver; the owner reads are grouped by the document in work, one read for an owner (D152); a cache of pieces with a byte limit (4 MB a call, 64 MB an export, 32 MB a rebuild); a piece with no live owner is an error ("the store is damaged"), never a shorter text |
| Every read through it | `export.rs` (`get_span`, `Export`), `query.rs` (`get_trace`, `search_query`, `stored_texts`, `TopByTime::finish`), `store.rs` (`Writer::rebuild`) | `get_span` and the copy order on whole texts; `get_trace` in two steps, its owners only among the documents it read (D154); the export with a list of every segment that owns a piece, apart from its rows, and a segment leaves it only when every row of its hours is a line (D153); previews up to 200 characters from the stored preview `pv_*` or the own values, never an owner read when `pv_*` is there; more than 200 characters from the owners of the pieces that hold them; the writer's `stored_texts`; the rebuild puts the texts together on the searcher of the last commit (also from an owner that the commit replaces) |
| The scan search over spans with a pointer | `crates/core/src/scan.rs`, `Store::build` | The text query of `input` and `output` is wrapped in the scan always (D151). A candidate: a live span with a pointer in the field (with the test switch `SCAN_SEARCH`: every span with a recipe, gate 2). A segment with no candidate is today's query in every way Tantivy asks a weight |
| One batch at a time for a store | `store.rs` (`ScanState::turn`, `Turn`) | A lock of tickets for each store, first come first served, taken for one batch and let go after its small index is searched and thrown away (D156) |
| The writer by hand (tests only) | `crates/core/src/hand.rs`, `testing::BY_HAND`, `crates/core/Cargo.toml` (`test-pieces-by-hand`), `.github/release-check.sh` | Lays out the document of a span from a layout that the test gives (own pieces and pointers by number): values with gaps, `p`, `o`, `r` (only with a pointer), `r_piece`, W, a stitch at every seam, `pv` (by characters), end bytes. Behind the test feature `test-pieces-by-hand` with its mark; the tests of `magpiedb` turn it on by a dev-dependency of the crate on itself; the release check refuses a library with the mark (D155) |
| Counts and hooks | `testing::owner_counts`, `OWNERS_DONE`, `OWNER_NAMES`, `DOC_READS`, `OWNER_CACHE`, `scan_batch_bytes`, `scan_turns`, `scan_log`, `scan_hold`, `count_on_threads` | The counts of 5.1 (column visits, pointer-piece occurrences, owner documents asked for, cache misses, bytes put together), the stored documents a read reads, and the scan lock |

**What a store with no pieces does more** (read in the code, not timed): for each call of `get_span`, `get_trace`, a page with previews, the writer's `stored_texts` and the rebuild, one look at four columns (`p_in`, `p_out`, `r_in`, `r_out`) of each segment it reads a document of; for each part of a text condition, one look at one column (`r_in` or `r_out`) of each segment; for an export, two columns of each segment at its start. No other read: `a_store_with_no_copies_reads_what_it_read` (`tests/copies.rs`), `a_page_of_50_rows_reads_no_stored_span` (`tests/previews.rs`) and `the_scan_reads_each_cut_text_whole` (`tests/pieces.rs`, nothing read by the scan with its switch off) pass with their counts unchanged.

**The tests, and how each failed before.** Every test of the reads compares with a control store that got the same spans with whole texts. "Before" is the code of `faac355` with the writer by hand (the writer is of this change, so the tests cannot run on `faac355` itself): the reads had no resolver. Kept: `results/anu72-step3/owners-3b1-before.txt`, `scan-3b1-before.txt`, `rebuild-3b1-before.txt`, and planted bug 11 below (the reads with no resolver, on the final code).

| Test | Before | Now |
|---|---|---|
| `tests/owners.rs` `the_hand_writer_lays_out_what_it_is_given` | passed (it tests the writer by hand, new in this change) | passes |
| `every_read_gives_the_whole_texts` (export, export by trace and from hour 1, `get_trace`, `get_span`, pages with previews of 0 to 1,000 characters, traces with previews; after a reopen and on a read-only open) | FAILED: the export gave the input of P as `papa pear !!` (its own piece and end bytes) | passes |
| `a_pointer_with_no_owner_is_an_error` (no owner; an owner in another hour; another trace; an owner replaced, dead and not purged, and after a purge) | FAILED: a short text, no error | passes |
| `one_pointer_run_crosses_many_owners` (V7: the run [1, 2] of two owners, a cache of 4 bytes) | FAILED | passes: two owners asked for, two read |
| `one_text_repeats_one_owner_beyond_cache` (N6: [A, B, A], a cache of 1 byte; and a span whose two texts point into one owner) | FAILED | passes: one owner read for the document |
| `the_columns_of_a_trace_hour_are_visited_once` | FAILED | passes: 11 visits for a span of the hour of 11 documents, 0 for a span that points only to itself |
| `pointer_only_refund_policy` (pointers only; a span whose words field is empty) | FAILED: `contains("fund pol")` found 0 for 1 | passes, with the switch on and off |
| `escape_variants_at_one_position` (escapes in pointer pieces and over the seam of two pointers) | FAILED: 1 for 2 | passes |
| `scan_batches_are_closed_by_text_bytes` (a limit of 300 bytes: [220], [400], [180]) | FAILED: no batch | passes, never two batches in work |
| `scan_workspace_larger_than_budget` (the form of 3b-1: a map of 2,000 owners, a cache of 1 KB; an export on an old searcher over a commit) | FAILED: 0 for 1 (also after a fix of the test's own owner numbers) | passes, no turn waited |
| `parallel_segment_fallback_releases_query_leases` (6 segments, a pool of 4 threads) | FAILED: 0 for 5 | passes, one batch in work at a time |
| `a_waiting_scan_gets_its_turn` (6.7 point 6: A holds, B waits, C waits: B before C) | FAILED: no lock (the test waited a minute) | passes |
| `a_rebuild_of_an_hour_with_pointers_writes_whole_texts` (`testing::DIRTY`; the owner replaced in the commit of the rebuild) | FAILED with the rebuild's resolver call taken out: span L without its pointer text | passes: the documents are the control's, value for value (`documents::same_documents`) |
| `tests/export.rs` `a_filtered_export_needs_an_owner_it_does_not_match` (an owner segment with no matching row; one that starts later; one passed while the row with the pointer waited for the next chunk) | planted bugs 3, 4, 5, 11 | passes |
| `tests/previews.rs` `fifty_rows_with_an_own_han_start_and_a_pointer` (pointers at characters 150, 199, 200, 201) | planted bugs 6, 7, 11 | passes: 50 stored documents and no owner for 200 characters, one owner for 201 |

Two test mistakes were found by the compare with the control store, not by the code: two pointers named the wrong owner numbers, and the first queue of layouts held one layout per span id (two copies of one span id). Both were fixed in the tests.

**Planted bugs** (`results/planted-bugs-anu72-step3.jsonl`, `"step": "3b-1"`; `results/anu72-step3/plant-3b1.py`, run in a scratch copy at `2e7713b`; the runs `owners`, `export`, `previews`): 11 bugs, **all caught**, and the code put back passed.

| n | Bug | Caught by |
|---|---|---|
| 1 | a read takes a deleted document as the owner | `a_pointer_with_no_owner_is_an_error` |
| 2 | the resolver visits the columns of the trace for each text | `the_columns_of_a_trace_hour_are_visited_once` |
| 3 | the export drops an owner segment that has no matching row | `a_filtered_export_needs_an_owner_it_does_not_match` |
| 4 | the export drops an owner segment that starts later (its owners are the segments the rows reach first) | `a_filtered_export_needs_an_owner_it_does_not_match` |
| 5 | the export lets a segment go when its row was only handed out | `a_filtered_export_needs_an_owner_it_does_not_match` |
| 6 | the preview is taken from a pointer's owner when `pv_*` is there | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| 7 | the limit of the preview is counted in bytes | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| 8 | the scan leaves out a span whose W is empty | `pointer_only_refund_policy` |
| 9 | a scan waits when nothing is held | four tests of the scan |
| 10 | the resolver of a rebuild leaves out an owner that is in `replaced` (bug 13 of the table of 3a-2) | `a_rebuild_of_an_hour_with_pointers_writes_whole_texts` |
| 11 | the code before 3b-1: no read puts a text together from owners | every read test (12 of 13 in `tests/owners.rs`), the export test, the previews test |

**The counts** (`results/anu72-step3/owners-3b1-counts.json`; `owners.rs` `counts_of_the_shape_of_real_lmcache`, ignored). A store laid out by hand in the SHAPE of `real-lmcache` (no text of it: `results/pieces-1f-real-lmcache.json` gives 767 traces of 63 spans on average, 94% of the cut text pointers, pieces of about 1 KB): 8 traces of 60 spans, one hour each, the input of span i points to the input and the output piece of every span before it and has one own piece of 1,000 bytes. The control store has the same spans whole. Doc store blocks of 1 MB, zstd 9 (D74); "MB unpacked" by Tantivy's block rule (`disk::unpacked`), each block once a call.

| Call | Store | Stored documents read | Column visits | Owners asked for | Cache misses | Blocks / MB unpacked |
|---|---|---|---|---|---|---|
| `get_span`, span 1 (2 pointer pieces, 1 owner) | by hand | 2 | 60 | 1 | 1 | 1 / 0.14 |
| `get_span`, span 30 (60 pointer pieces, 30 owners) | by hand | 31 | 60 | 30 | 30 | 1 / 0.14 |
| `get_span`, span 59 (118 pointer pieces, 59 owners) | by hand | 60 | 60 | 59 | 59 | 1 / 0.14 |
| `get_span`, span 1 / 30 / 59 | control | 1 | 0 | 0 | 0 | 1 / 1.06, 1.06, 0.35 |
| the page of 50 with previews of 200 characters | by hand | 50 | 0 | 0 | 0 | 1 / 0.14 |
| the page of 50 with previews of 201 characters | by hand | 51 | 60 | 50 | 1 | 1 / 0.14 |
| the page of 50, 200 or 201 characters | control | 50 | 0 | 0 | 0 | 4 / 3.67 |
| `get_trace` of 60 spans | by hand | 60 (its own) | 0 | (from the documents read) | 0 | |

Read with care: in this store a trace is one segment of 0.14 MB, so every owner of a trace is in the one block the span is in; a store with many traces in a segment has owners in other blocks (not measured: the real numbers come with the writer of 3b-2). The count of owner reads of `get_span` grows with the owners of the text (59 for the last span of a chat of 60 calls), as the design said (5.1: "no rule says that owner reads are under the pointer runs").

**The bytes of a scan batch** (`results/anu72-step3/scan-3b1-batch-bytes.json`; `tests/scan_memory.rs`, ignored, an allocator of its own): the peak of the bytes in use during one count that the scan answers in one batch, over the bytes in use before it. One run. Written down, not a bound (6.7 point 5).

| Kind of text | Text bytes of the batch | Peak bytes in use | Peak / text |
|---|---|---|---|
| few words, many times | 4,000,000 (40 texts) | 16,031,867 | 4.0 |
| many different words | 4,000,000 (40) | 62,573,239 | 15.6 |
| Han | 3,999,920 (40) | 19,016,617 | 4.8 |
| JSON escape variants | 4,000,000 (40) | 21,325,194 | 5.3 |
| one text of 6 MB (a batch alone) | 6,000,000 (1) | 115,455,651 | 19.2 |
| a large map (5,000 owners; 20 texts of 200 pointers) | 243,090 (20) | 14,635,523 | 60.2 |

The batch size stays 4 MiB (D157): OPEN for the main session. A text larger than a batch is a batch alone by the rule, so its bytes are not bounded by the batch size (19 times its bytes in this run).

**Suites** (on the code of `ddd2897`: the later commits change docs only; this checkout, one after the other; each result read from its log). `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 25 test files, 296 passed, 0 failed, 13 ignored (`tests/model.rs` 21, `tests/owners.rs` 13). The same with `MAGPIE_TESTING_CUT_TEXTS=1`: 296 passed, 0 failed. `cargo test --release -p magpie-server`: 66 passed, 0 failed. `bench/magpie/run.sh dev zstd9-b1048576`: 22 checks `ok=true`, 0 wrong; `... live`: 12 `ok=true` (the times of these runs are not results: not a quiet run). Node (`npm ci && npm run build && npm test`): 281 tests, 281 pass. The release check: the Node library of that build has no test feature; a release build of the Node binding with `--features magpiedb/test-pieces-by-hand` is refused (`release-check.sh`, exit 1). Not run: Python, the crash test, the S3 tests (no code of theirs changed).

**What differs from the design.** (1) The tests are in `tests/owners.rs`; the pointer forms of `pointer_only_refund_policy`, `escape_variants_at_one_position` and `scan_batches_are_closed_by_text_bytes` are there, and their gate-2 forms stay in `tests/pieces.rs`. (2) "A text has a pointer" is "its recipe is not its own run", not "`r_in` has a value": the cut of build step 2 writes the recipe of every cut text (D150). (3) The scan wraps the text query always, not only with the test switch (D151). (4) The owner reads are grouped by the document in work for whole texts (D152). (5) `scan_workspace_larger_than_budget` and `parallel_segment_fallback_releases_query_leases` have no reader budget and no cells (gate 4, D156). (6) One test more than the list: `a_waiting_scan_gets_its_turn` (6.7 point 6 names it for 3b-1). (7) The counts are per store and per process (`testing::owner_counts`, `OWNERS_DONE`), not in `testing::WORK`. (8) The writer by hand counts `o_in` in words of the plain analyzer (no reader of 3b-1 reads it) and puts a stitch at every seam, glued pairs of pointers too (it has no table). (9) Planted bug 4 ("an owner segment that starts later") is the owner list of the segments that the rows reach first. (10) The batch size is not changed by the measure (D157).

**Limits.** One machine. Nothing timed. The documents with pointers are made by hand, not by the pointer writer of 3b-2; what that writer makes can differ (stitches at glued pairs, positions of `o_in`, rule 2 of the cut). The store of the counts is synthetic, in a shape of the data set, and small (a trace is one segment and one block). The bytes of a batch are of one run and count the Rust allocations only. Not tested here: S3 cold reads, an export of more than one chunk of owners' maps (the map cache forgets every map when its bytes pass the limit), a read-only store that follows a writer through commits that change owners (one reopen and one read-only open are tested).

**What is left for 3b-2.** The pointer writer (the table, the plan of a span in `apply`, W, a stitch at every seam, the stored preview, the conservative rule of 3.7 with the hard cases by row), the end of the test switch `CUT_TEXTS` and of the recipe for a text with no pointer (2.2), `Options::pieces`, and the counts and measures of gate 3b that need real pointers (the bytes of the seven data sets, the hours that end PLAIN, `get_span` and the page of 50 on real data). The model test checks 1, 2, 4, 5 of 12.1 with pointers.

## F68. Pieces, build step 3, change 3b-2: the pointer writer; `Options::pieces` is real

**Status: BUILT, TESTED and COUNTED. Not timed** (the timed runs are for the main session, on a quiet machine). Date: 2026-12-02. Base: `main` at `5bbfc17` (the merge of change 3b-1). Branch `t3/piece-resolver-reads`. Design: `docs/DESIGN-PIECES.md` version 7, 3.4 to 3.7, 5.3, 12.1 to 12.4, "Change 3b-2". Decisions D157 (written again), D158 to D166. One machine (macOS, Apple silicon, AC power), busy with other runs: no time of this section is a result.

**In plain words.** Until now a store with pieces cut a long text into pieces and kept every piece itself. Now, with `Options::pieces` on, when a span sends a piece that an earlier span of the same trace and hour already holds, the span keeps only the NUMBER of that piece (a pointer), and the reads put the text together from the span that owns it (F67). On the seven data sets the store is smaller, and every text and every checked answer is the same as with pieces off. The rule is careful: when a span that others point to is written again, its hour of the trace is written again whole (no pointers), and a trace that the writer did not know from its first span writes whole texts. Gate 3c makes the first case cheaper; gate 4 makes the search fast.

**No format change.** `SCHEMA_VERSION` stays 11: the 15 fields of pieces were in the format since gate 1; the writer now fills them. A store with the option off writes and reads as before (`Options::pieces` is off by default; the feature `pieces-default` turns it on for whole test suites only, D95).

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The table and the plan of a text | `crates/core/src/plan.rs` (`Tables`, `Table`, `Entry`, `plan`) | Steps 5 to 8 of 3.5: each piece by its identity (a hit in the same batch compares the bytes), the copy rule (a run of repeats under 512 bytes stays own text), the numbers of the own pieces from the counter, the entries (POINTED, GLUED; also for a copy and a hit with other bytes, D158; no POINTED for a pointer to the span itself, D159), the values with a gap between two runs of own pieces, the recipe only for a text with a pointer (2.2), `r_piece`, W, a stitch at every seam, the stored preview (a pointer piece inside the first 200 characters) |
| The plan of a span in `apply` | `store.rs` `Writer::apply`, `Writer::row2` | Step 1, the guard of the numbers (at `MAX_PIECE` = 2^56 every text is whole); 3.4, the first write of a commit decides if a trace shares (new, deleted in this commit, or its cached facts have tables); 3.7, the conservative rule: every replaced text is lost, row 1 by the table (`Tables::lose`, in the version's own hour), row 2 by the index (an `r_piece` term in the range of an own run), every doubt marks the hour dirty and PLAIN; a text to a dirty hour is not planned |
| The cut on the caller's thread | `span.rs` `to_doc` (a `CutText` with the identity of each piece), `put_texts` | The text goes into the document at its place, with the piece fields, on the writer thread |
| PLAIN after a rebuild | `store.rs` `Writer::rebuild`, `Facts::plain_hour` | A rebuilt hour has no table and its facts say "no piece" |
| The option | `Options::pieces`, `Store::open` (the hasher, the references), the replay | Real. The test switch `CUT_TEXTS` and the variables `MAGPIE_TESTING_CUT_TEXTS`, `MAGPIE_TESTING_SCAN_SEARCH` are gone; `magpie-stress --cut` and `CUT=1` are refused (D160) |
| The doors | `magpie-server --pieces` (and `import`), `magpie-stress crash --pieces`, `PIECES=1 bench/magpie/run.sh` (the counts of the writer in the result), the option in the Node and Python packages (it was there) | |
| Counts and hooks | `testing::piece_counts`, `PIECES_DONE`, `PIECE_NAMES` (20, D164); `TABLE_LIMIT`, `NEXT_PIECE`, `REBUILD_CACHE` | |

**The review of 3b-1, done first** (`/tmp/magpie-3b1-review.md`). (1) P2: a field of pointers next to a plain field of the other text could not be read (`owners.rs`: `keep_own`, `build`). Reproduced with the real writer and by hand (`results/anu72-step3/mixed-3b2-before.txt`: "the store is damaged: span \"pointer-in\" ... owns 0 pieces of its output and has 1 values"), then fixed; tests `a_pointer_text_next_to_a_plain_text` in `tests/pointers.rs` and `tests/owners.rs` (both directions, and an owner with a plain other field); the fixture of `tests/owners.rs` that said "a plain input" and gave none now gives one. (2) `ScanState::batches` keeps no list in a store of the product: the list starts only when a test asks (`testing::scan_batches`). (3) D157 written again with the review's view (below). (4) The timing note: in a segment where a text has a recipe (since 3b-2: a text with a pointer), each part of a text condition walks the columns of every document of the segment for its candidates (`scan.rs` `candidates`), before the query is given to today's weight for the rest; on a store with pointers nearly every segment has one. Not timed here: for the main session. (5) The feature unification of `test-pieces-by-hand`: written in `crates/core/docs/agent-pieces.md`; the release paths run `release-check.sh`.

**The tests, and how each failed before.** Every test of the writer gets a control store with pieces off and the same calls, and after each commit checks I1, I2, I3 and the form of the fields on what the INDEX says (`tests/shared/invariants.rs`, from `testing::pieces_of`). "Before" is planted bug 22, the code before this change in what it writes (no text planned, every text whole): `results/planted-bugs-anu72-step3.jsonl`, step "3b-2", n 22. The purge and the mask tests were run with it by hand (`results/anu72-step3/before-3b2-delete-mask.txt`).

| Test | Before | Now |
|---|---|---|
| `tests/pointers.rs`, 22 tests (12.2 and more): a chat of 20 calls; a pointer text next to a plain text (the review); exhaustion and a reopen (R4); a kept owner at exhaustion (V3); a trace over the cache limit and one that never shares again (V6); PLAIN is the end; an upsert after the table is full; one batch over the table limit; an own-only text in a new order; a long live run and a dead run; an equal hash is not an equal piece; numbers above `u32`; two copies and an upsert; the parent pattern; row 2 after a reopen; a pending version of a dirty hour; an owner that moves to another hour (in the cache and after a reopen); a batch with a pointer, another trace and the owner's update, killed between the two commits (a child process; Os and Disk; one and two dirty hours); two owners with numbers that follow each other; a stored preview after an own Han start | 19 of the 22 FAILED with bug 22 (the other three test texts written whole, which the old code also wrote: `exhaustion_survives_a_reopen`, `uncached_plain_trace_never_restarts_sharing`; and the child half of the crash test, which does nothing alone) | pass |
| `tests/model.rs`: check 2 (I1, I2, I3 in every store of a case that can hold pointers: after each commit and reopen, in the crash copies, read-only, after an export loaded), check 4 (floors: pointer pieces, stitches, rows 1 and 2, rebuilds, whole texts because the trace does not share, the shapes), the shapes of pointers (a history of the trace, a block twice, an input that is an output, the parent pattern, a move to the hour before or after) | FAILED with bug 22 (`model_cut` and `model_rebuild`: no pointer, the floors) | pass: in the run of `model_cut` alone, 1,768 pointer pieces and 509 stitches checked, 12 to 18 hard cases of row 1 and 25 of row 2 |
| `tests/delete.rs` `the_bytes_of_pointed_pieces_are_gone_after_a_purge` (12.3; Os, Disk, None: a secret in a pointed piece, in W, in a stitch, in the stored preview, in an old version of a pointer span, in a pending span with pointers) | FAILED: "p has no pointer" | pass |
| `tests/mask.rs` `nothing_private_reaches_the_store`, its new part with pointers (Os, None: an address over a cut of the text as sent; a rule whose replacement it matches again, so a second masking shows; a replay with and without the policy; an upsert of an owner that rebuilds its hour) | FAILED: "p has no pointer, stitch or stored preview" | pass |
| `plan::tests::a_missing_entry_below_the_stop_place_is_a_doubt` (unit) | planted bug 8 | pass |
| `tests/owners.rs` `a_pointer_text_next_to_a_plain_text` (the review's P2) | FAILED (`mixed-3b2-before.txt`) | pass |
| `tests/rebuild.rs` `a_panic_in_a_rebuild` (seen to fail once: "another writer has this store open") | FAILED with a delay of 300 ms in the thread that waited for room: it held a clone of the store after its answer | pass: the thread is joined before the reopen (a test fault, not the store) |
| `tests/copies.rs` `a_root_filter_takes_the_least_copy_of_the_root` (ignored) | fails: (0, 1) for (0, 0) | still fails: item 33 of ANU-81 (gate T), D166 |
| `magpie-stress bigtrace-work --rebuild` (12.2 `a_trace_of_100000_spans_work_count`, the form of gate 3b) | no owner count in the result | pass: the rules of 5.1 hold on 100,000 spans with pointers (below) |

**The store bytes of the seven data sets, pieces off against on** (`results/anu72-step3/measure-3b2.sh`: a load by `magpie-bench ingest`, the default doc store zstd9-b1048576, `disk::parts` right after the load; `disk-parts-3b2-<set>-<off|on>.json`, the table by `disk-table-3b2.py` -> `disk-table-3b2.json`; MB of 10^6 bytes). "text index": the word lists, span lists, positions and norms of `input` and `output`; "W", "stitches", "r_piece": the same of those fields; "piece columns": `p`, `o`, `r` of both texts; "rest": everything else (the same off and on). `real-swe-smith-full-history` is `real-swe-smith` with the whole history of a trace in each model call (`full-history.py`, made from the data set, 12.6 GB): a shape like `real-lmcache` with other text.

| data set | raw MB | store off / on (MB) | on / off | stored documents off / on | text index off / on | W | stitches | `r_piece` | piece columns | rest (equal) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| real-lmcache-new | 178.4 | 67.5 / 61.4 | **0.909** | 15.9 / 15.5 | 47.5 / 37.2 | 2.8 | 0.8 | 0.3 | 0.6 | 4.1 |
| real-wildchat | 899.3 | 598.5 / 589.2 | **0.984** | 195.2 / 196.2 | 306.1 / 270.8 | 18.9 | 1.0 | 1.5 | 3.6 | 97.1 |
| real-swe-smith | 1,195.3 | 397.4 / 345.7 | **0.870** | 98.0 / 97.0 | 270.6 / 189.8 | 18.1 | 5.5 | 2.9 | 3.6 | 28.9 |
| small | 1,132.5 | 535.5 / 532.1 | **0.994** | 166.1 / 166.0 | 265.1 / 208.2 | 35.1 | 10.2 | 2.7 | 5.5 | 104.4 |
| real-swe-smith-full-history | 12,645.9 | 2,978.1 / 763.7 | **0.256** | 287.6 / 104.1 | 2,662.3 / 286.0 | 191.1 | 130.3 | 11.7 | 12.3 | 28.2 |
| real-lmcache | 2,525.6 | 680.9 / 130.3 | **0.191** | 75.6 / 17.5 | 601.2 / 54.1 | 32.5 | 17.9 | 2.3 | 1.8 | 4.2 |
| heavy | 4,757.9 | 2,034.4 / 1,206.1 | **0.593** | 553.9 / 406.5 | 1,466.0 / 422.0 | 303.1 | 47.1 | 8.7 | 4.1 | 14.5 |

Per byte of raw data: off 0.378, 0.666, 0.332, 0.473, 0.236, 0.270, 0.428; on 0.344, 0.655, 0.289, 0.470, 0.060, 0.052, 0.253 (same order). After the extra load (upserts and scores): `small` 605.0 MB off, 603.3 MB on; `heavy` 2,219.7 off, 1,432.1 on.


**STOP RULE: not hit.** Every data set is smaller with pieces on (the last column). Every text reads back: the export of the store with pieces is the export of the store with pieces off, line for line, on all seven (`same-export-3b2-<set>.json`: 0 places that differ). Every checked answer is right: Q1 to Q8 on the six sets with a truth file, and Q12 to Q23 after the extra load on `small` and `heavy` (`measure-3b2.jsonl`: `checks_wrong` empty); `real-swe-smith-full-history` has no truth file (it is made here): its proof is the export.

**Where the bytes are.** The text index is what pieces win (`real-lmcache` 601 -> 54 MB, the full history 2,662 -> 286 MB, `heavy` 1,466 -> 422 MB). W is the largest new part, and on the sets with little repeat it eats most of the win: `small` wins 57 MB of text index and pays 35 MB of W, 10 MB of stitches, 8 MB of `r_piece` and columns; `real-wildchat` wins 35 MB and pays 25 MB. The stored documents gain only where whole histories repeat (`real-lmcache` 75.6 -> 17.5 MB, the full history 288 -> 104, `heavy` 554 -> 407): zstd with blocks of 1 MiB already packs a repeat that is in the same block. The design's remedy for W (a W that is shared by the spans of an hour) is "later" (section 14); before it, the size of W per data set is here.

**The counts of 4.3** (the writer's counts of each load with pieces, `writer_counts` in `measure-3b2.jsonl`; for `heavy` from its ingest file). Seams and stitches are equal on every set: a stitch at every seam (no seam had no word in its 16 positions).

| data set | texts planned | with a pointer | new pieces | pointer pieces | copies | seams = stitches | stored previews |
|---|---:|---:|---:|---:|---:|---:|---:|
| real-lmcache-new | 62,725 | 10,844 | 121,771 | 34,967 | 3,566 | 12,240 | 2,415 |
| real-wildchat | 501,323 | 63,520 | 805,070 | 134,306 | 12,164 | 7,920 | 62,197 |
| real-swe-smith | 382,268 | 97,745 | 675,414 | 327,150 | 33,418 | 106,448 | 26,197 |
| small | 914,622 | 191,788 | 1,018,985 | 285,773 | 49,596 | 157,979 | 191,780 |
| real-swe-smith-full-history | 427,551 | 205,286 | 816,022 | 8,008,138 | 38,999 | 3,781,961 | 179,895 |
| real-lmcache | 67,274 | 27,638 | 141,495 | 1,693,660 | 4,006 | 498,598 | 25,544 |
| heavy | 194,181 | 58,638 | 1,070,829 | 2,762,325 | 1,857 | 715,491 | 58,511 |


The loads of the bench write each trace new and in one go, with no `upsert`: no trace "did not share" and no hour ended PLAIN (both 0 by count and by bytes), no hard case, no hit with other bytes, no piece the table did not learn. The extra load of `small` (82,162 upserts of spans of committed traces) is where hours go PLAIN: in a NEW process after the load, the traces are not in the writer's cache, so they do not share (3.4) and every upsert of a span with own pieces goes to row 2.

| extra load, pieces on (`extra-3b2-<set>-on.json`) | upserts | row 2 hard | row 2 proved | trace hours rebuilt (now PLAIN) | text bytes rebuilt whole (of the load's text) | texts whole: the trace does not share (bytes, of the load's text) | texts to a dirty hour |
|---|---:|---:|---:|---:|---:|---:|---:|
| `small` | 82,162 | 14,449 | 47,980 | 7,919 | 81.6 MB (9.35%) | 11,744 (8.0 MB, 0.91%) | 81,317 |
| `heavy` | 11,921 | 9,909 | 1,819 | 841 | 436.8 MB (9.26%) | 341 (12.7 MB, 0.27%) | 18,027 |

So in this test of updates about a tenth of the text bytes ended in PLAIN hours, and the stores stayed smaller than with pieces off (above). This is the cost that gate 3c (a text that did not change keeps its part) is for: most of these upserts send the same text again.

**Reads on a real store** (D157 and the read counts of 3b-2; `crates/core/tests/real_reads.rs`, ignored, run by `results/anu72-step3/reads-3b2.sh` on a store loaded with pieces and opened read-only; `reads-3b2-<set>.json`). `get_span` of 1,000 spans with a pointer and 1,000 with none, spread over the store; 20 pages of 50 rows of `search_query` with previews of 200 and of 1,000 characters; the blocks and MB unpacked by the block rule of a fresh write with blocks of 1 MiB (as in F67; a merge that stacks blocks keeps their places, so the blocks on disk can differ); the scan: one count for each of 10 text conditions (a word of W at three ranks by document count, as `words`, `prefix` and `contains`, and a phrase of two words of a span with a pointer), the peak of the bytes in use above the bytes before it (an allocator of its own; one count at a time, nothing else in the process). No query text is in the files: its kind and its length only.

| data set | spans / with a pointer | get_span, pointer: docs read mean / p99 / max | owners read mean | blocks mean / max | MB unpacked mean / max | get_span, no pointer: docs / MB mean | page of 50, 200 chars: docs / owners / MB max | page of 50, 1,000 chars: docs mean / owners mean / MB mean | scan: peak MB max | scan: texts read for one part | batches |
|---|---|---|---|---|---|---|---|---|---|---|---|
| real-lmcache-new | 48,034 / 10,511 | 2.2 / 4 / 5 | 1.2 | 1.0 / 2 | 1.0 / 2.0 | 1.0 / 1.0 | 50 / 0 / 3.2 | 59.6 / 9.7 / 2.0 | 27.8 | 10,844 | 22 |
| real-wildchat | 454,445 / 60,603 | 2.0 / 2 / 4 | 1.0 | 1.0 / 2 | 1.0 / 2.0 | 1.0 / 1.0 | 50 / 0 / 2.0 | 57.1 / 7.1 / 1.5 | 33.0 | 63,520 | 37 |
| real-swe-smith | 341,370 / 93,327 | 2.2 / 4 / 9 | 1.2 | 1.0 / 2 | 1.0 / 2.1 | 1.0 / 1.0 | 50 / 0 / 4.0 | 56.0 / 6.0 / 2.5 | 26.9 | 97,745 | 107 |
| small | 809,982 / 186,866 | 2.3 / 4 / 5 | 1.3 | 1.0 / 2 | 1.0 / 2.0 | 1.0 / 1.0 | 50 / 0 / 10.0 | 59.6 / 9.7 / 7.4 | 39.0 | 191,788 | 80 |
| real-swe-smith-full-history | 341,370 / 198,626 | 16.7 / 73 / 107 | 15.7 | 1.1 / 3 | 1.1 / 3.0 | 1.0 / 1.0 | 50 / 0 / 5.0 | 54.5 / 4.5 / 2.6 | 23.6 | 205,286 | 2766 |
| real-lmcache | 48,034 / 27,114 | 16.5 / 46 / 57 | 15.5 | 1.2 / 3 | 1.1 / 3.0 | 1.0 / 1.0 | 50 / 0 / 3.0 | 55.9 / 5.8 / 2.2 | 22.9 | 27,638 | 586 |
| heavy | 126,502 / 58,638 | 8.3 / 21 / 25 | 7.3 | 1.1 / 2 | 1.1 / 2.1 | 1.0 / 1.0 | 50 / 0 / 6.1 | 54.8 / 4.8 / 5.0 | 30.7 | 58,638 | 881 |


What it says. (1) `get_span` of a span with a pointer reads 2 stored documents on average where a text repeats a little; where a call sends its whole history it reads one owner for each earlier call it repeats: 16.5 on `real-lmcache` (p99 46, at most 57), 16.7 on the full history (p99 73, at most 107), 8.3 on `heavy`. The blocks it unpacks stay 1 to 3 (the owners of a trace are in the blocks near it after a load in trace order): 1 to 3 MB. (2) A page of 50 with previews of 200 characters reads the 50 rows and NO owner (the stored preview), on every set. With 1,000 characters it reads 4.55 to 9.65 owners for the page, on average (the mean of each data set; `results/anu72-step3/reads-3b2-*.json`). (3) The scan reads EVERY text with a pointer for each part of a text condition: 10,844 to 205,286 texts in 22 to 2,766 batches; the peak of one count was 22.9 to 39.0 MB above its start. These are the real peaks for D157: under the starting budget of 64 MiB, with one count at a time. Not measured: several counts at once (the lock lets one batch work at a time per store, the texts read and the results of each count are held by each), a text larger than a batch (none of these sets has one over 4 MiB: F67 measured 115 MB for one text of 6 MB).

**12.2 `a_trace_of_100000_spans_work_count`, the form of gate 3b** (`results/anu72-step3/bigtrace-work-3b2-rebuild.json`; `magpie-stress bigtrace-work --rebuild`): one trace of 100,000 spans in one hour, with pieces: 57,242 texts put together through owners in its rebuild, 117,422 pointer-piece occurrences, 90,465 owner documents asked for; owner documents read 840 with the rebuild's cache at 32 MB (the design) and at 1 GB, 82,302 at 64 KB (`testing::REBUILD_CACHE`). The rules of 5.1 hold: column visits are the 100,000 documents of the hour, once; cache misses are at most the owner documents asked for; with a cache that holds the text of the hour, at most the documents of the hour; nothing is asked with no pointer (the two cases with pieces off: 0).

**12.4.** `cargo test --release -p magpie-server --features magpiedb/pieces-default`: 66 passed, 0 failed (`testdata/query-examples.json` with every store making pointers; but no text of the examples is long enough to be cut, 245 bytes at most: it proves the option's way through the server, not pointers). Node (`--features magpiedb/pieces-default`): 281 tests, 281 passed. Python (the same feature): 27 tests, OK. `magpie-stress crash --pieces --n 20`: `--durability disk`, `os`, `--big-from 2`, `--rebuild 7`: 20 kills each, 0 acknowledged writes lost, pass (`stress-crash-3b2-pieces-*.json`; 1,587 texts cut in the disk run). `magpie-stress bigtrace` (no pieces form): pass. `bench/magpie/run.sh dev zstd9-b1048576` and `... dev zstd9-b1048576 live`, plain and with `PIECES=1`: every answer right (exit 0; result files in a folder of their own, not results). S3: not run (it needs the AWS credentials: last, by the rule of the project).

**Planted bugs** (`results/planted-bugs-anu72-step3.jsonl`, step "3b-2": `results/anu72-step3/plant-3b2.py`, in a scratch copy, the runs `pointers`, `model` (`model_cut` and `model_rebuild`), `unit`, `previews`, `pieces`; round 1 at `9bbec75`, round 2 at `57cba07`). The 21 of the design (15 and 20 in two forms) and 22, the code before this change. **All caught**, the code put back passed after each round. Round 1 did NOT catch 17 and 18: no test made their shape (the previews test of the design uses the writer by hand, and no text of the model puts a pointer inside its first 200 characters unless its own start has characters of 3 bytes). Two tests were added, each seen to fail with its bug, and round 2 caught both. Bug 3 was not caught in a first run either (no test moved an owner to another hour): `an_owner_moves_to_another_hour` and the model shape "a move to the hour before or after" were added before the round of the table. Bug 2 is planted as "POINTED only for an entry of an earlier BATCH" (an entry knows its batch, not its commit). Bug 7 gives no wrong answer (a look in the index that finds a version the first upsert has replaced): it is caught by a count (D163). Bug 8 has no path in this change (D158): it is caught by a unit test of `Tables::lose`.

| n | Bug | Caught by |
|---|---|---|
| 1 | a replaced text that a span points to gets fresh numbers and its hour is not dirty: row 1 marks no hour when it cannot prove | `a_pending_version_of_a_dirty_hour_is_not_looked_up`, `an_owner_moves_to_another_hour`, `an_upsert_after_the_table_is_full` (+6) |
| 2 | POINTED is not set for a pointer of the same commit: only an entry of an earlier batch gets it | `a_pending_version_of_a_dirty_hour_is_not_looked_up`, `an_owner_moves_to_another_hour`, `an_upsert_after_the_table_is_full` (+3) |
| 3 | a span that moves to another hour leaves its old hour clean: the lost texts and the hard hours of row 2 are taken in the NEW hour | `an_owner_moves_to_another_hour`, `model_cut` |
| 4 | the table outlives delete_trace: the trace written again after the delete keeps the tables it had (pending, or of the cache) | `model_cut` |
| 5 | a trace that was not in the cache makes a pointer: it gets a new table | `a_chat_reads_back_and_holds_the_invariants`, `crossing_trace_cache_limit`, `model_cut` (+1) |
| 6 | on a miss the look in the word list of r_piece is left out: row 2 proves every old version | `an_owner_moves_to_another_hour`, `crossing_trace_cache_limit`, `model_cut` (+2) |
| 7 | a pending fact of a dirty hour is looked up in the index as an old committed version (row 2 for a pending version with no known piece part) | `a_pending_version_of_a_dirty_hour_is_not_looked_up` |
| 8 | a missing entry below the stop place is taken as no pointer | `plan::tests::a_missing_entry_below_the_stop_place_is_a_doubt` |
| 9 | the table grows over its limit inside one batch: the limit is looked at only for the first span of a batch | `one_batch_over_the_table_limit` |
| 10 | a new text points to a piece of the version it replaces: a proved row 1 takes no entry out | `an_own_only_text_in_a_new_order`, `model_cut`, `model_rebuild` |
| 11 | the table of an hour is kept when the hour gets dirty (and when it is rebuilt): make_plain does nothing | `model_cut`, `model_rebuild`, `plain_is_the_end` |
| 12 | a PLAIN hour gets a piece column: the plan gives a PLAIN hour a new table | `model_cut`, `plain_is_the_end` |
| 13 | an upsert of a span id with two copies checks one copy (of the cache) | `model_cut` |
| 14 | no gap between two own runs | `an_own_only_text_in_a_new_order`, `model_cut`, `model_rebuild` |
| 15a | W has all words (of the own pieces too) | `a_chat_reads_back_and_holds_the_invariants`, `a_long_live_run_and_a_dead_run_with_a_larger_start`, `an_own_only_text_in_a_new_order` (+4) |
| 15b | W has only the words of the first pointer piece | `a_chat_reads_back_and_holds_the_invariants`, `an_own_only_text_in_a_new_order`, `crossing_trace_cache_limit` (+3) |
| 16 | a seam gets no stitch when an earlier span has the same seam (the rule of step 1f) | `a_chat_reads_back_and_holds_the_invariants`, `model_cut`, `model_rebuild` (+1) |
| 17 | a glued pair of two pointers gets no check of GLUED: two pieces of two owners with numbers that follow each other get no stitch | `two_owners_with_numbers_that_follow_each_other` (round 2: no test made the shape in round 1; the test was added) |
| 18 | the preview is stored only when the text starts with a pointer | `a_stored_preview_after_an_own_han_start` (round 2: no test made the shape in round 1; the test was added) |
| 19 | a table hit in the same batch does not compare bytes | `an_equal_hash_is_not_an_equal_piece` |
| 20a | after the numbers ran out, a text is cut: the plan runs with the counter at 2^56 | `exhaustion_survives_a_reopen` |
| 20b | with the option off a text is cut: a store with pieces off cuts and plans | `a_chat_reads_back_and_holds_the_invariants`, `a_pending_version_of_a_dirty_hour_is_not_looked_up`, `an_upsert_after_the_table_is_full` (+6) |
| 21 | r_in is left out for a text with a pointer to the span itself (a piece of the text a second time) | `model_cut`, `model_rebuild` |
| 22 | the code before change 3b-2 in what it writes: no text is planned, every cut text is written whole (no piece, no pointer) | 19 tests of `tests/pointers.rs`, `model_cut`, `model_rebuild`, `the_option_makes_pointers_and_changes_no_answer` |

**Privacy (12.3), planted again** (the same file, step "3b-2 mask (12.3)": `results/anu72-step3/plant-3b2-mask.py`, the runs `--lib mask::` and `--test mask`, at `3705356` and `57cba07`): the 20 bugs of ANU-46 (`results/planted-bugs-anu46.jsonl`; 1 and 6 written for today's code) and two new: the cut runs before the mask; a span read back from the log is masked a second time (to see it, the pointer part of the mask test has a rule whose replacement it matches again). **All 22 caught**; round 1 had planted only one of the two edits of bug 2 (a fault of the script), round 2 planted both and caught it.

| n | Bug | Caught by |
|---|---|---|
| 1 | masking after the log record (spans): the record is made from the spans as they came | `nothing_private_reaches_the_store` |
| 2 | masking after the log record (scores): the record is made from the scores as they came | `nothing_private_reaches_the_store` (round 2) |
| 3 | attributes skipped: the string values of attributes are not masked | `ids_names_and_labels_are_not_masked`, `nothing_private_reaches_the_store` |
| 4 | scores skipped: write_scores does not mask | `nothing_private_reaches_the_store` |
| 5 | the upsert path skipped: only write masks | `nothing_private_reaches_the_store` |
| 6 | overlap resolved on the changed text: one rule after the other, each on the text the rule before left | `mask::tests::overlaps` |
| 7 | Luhn check off: every card shape that starts with 2 to 6 is masked | `counts_and_what_a_policy_leaves_alone`, `mask::tests::builtin_rules` |
| 8 | events skipped: the string values of events are not masked | `nothing_private_reaches_the_store` |
| 9 | the error text skipped | `nothing_private_reaches_the_store` |
| 10 | the output skipped | `nothing_private_reaches_the_store` |
| 11 | the label of a score skipped: only the comment is masked | `nothing_private_reaches_the_store` |
| 12 | dropAttributes not applied | `mask::tests::dropped_attribute_paths`, `nothing_private_reaches_the_store` |
| 13 | only the top level of attributes is masked: lists and nested objects are skipped | `ids_names_and_labels_are_not_masked`, `nothing_private_reaches_the_store` |
| 14 | a JSON escape before a match is not seen: the n of \n counts as a letter of the text | `mask::tests::builtin_rules`, `nothing_private_reaches_the_store` |
| 15 | overlap: the longest match wins before the earliest start | `mask::tests::overlaps` |
| 16 | a refused batch is counted: the counts go up before the write is accepted | `counts_and_what_a_policy_leaves_alone` |
| 17 | a wrong policy is found at the first write, not at the open: open takes any policy | `a_wrong_policy_fails_the_open` |
| 18 | the phone check off: a run of more than 15 digits after + is masked in part | `mask::tests::builtin_rules` |
| 19 | the address check off: a part of 1.2.3.4.5 is masked | `mask::tests::builtin_rules` |
| 20 | the card check does not look at what is next to the match: a part of a UUID or of a fraction is masked | `mask::tests::builtin_rules` |
| 21 | the cut runs before the mask: a span with a text that is cut goes into the index as it came (the log record is masked) | `nothing_private_reaches_the_store` |
| 22 | a span read back from the write log is masked a second time (the replay at open masks the spans of the log with the policy of the store) | `nothing_private_reaches_the_store` |
**Suites** (this checkout; the core suites on the code of `b2757e9`, the packages on `4af36d5`; the later commits change docs, the bench and result files; each result read from its log). `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 27 test binaries, 321 passed, 0 failed, 16 ignored. The same with `--features pieces-default` (every store of every test makes pointers): 321 passed, 0 failed, 16 ignored. `cargo test --release -p magpie-server`: 66 passed, 0 failed, 9 ignored; with `--features magpiedb/pieces-default`: 66 passed. Node: 281 of 281, plain and with the feature. Python: 27 tests OK, plain and with the feature. `bench/magpie/run.sh dev zstd9-b1048576` and `... live`, plain and `PIECES=1`: pass. The stress runs above: pass. `python3 docs/agents/check-split.py`: pass (root + `crates/core/AGENTS.md` was 25,036 bytes since 3b-1, over the limit of 24,576: the file list of build step 3 moved to `agent-pieces.md`, 23,570 now). The loads of the seven data sets ran on binaries of two commits (the field `code` of `results/anu72-step3/measure-3b2.jsonl`; each off/on pair on one commit): `real-lmcache-new`, `real-wildchat`, `real-swe-smith` and `small` on `252ea16`, the full history, `real-lmcache` and `heavy` on `7234e9b` (between the two the core changed only comments in `disk.rs`; the review of 3b-2 checked it); what changed in the core after it is tests, comments, docs, the test hook `REBUILD_CACHE` and no line of the writer.

**What differs from the design.** (1) The tests of 12.2 that need the writer are in `tests/pointers.rs`, not `tests/pieces.rs` (D164); `fifty_rows_with_an_own_han_start_and_a_pointer` stays a test of the writer by hand, and its form with the writer is `a_stored_preview_after_an_own_han_start`. (2) The table keeps an entry for a copy and a hit with other bytes (D158), and a pointer to the span itself sets no POINTED (D159). (3) Row 2 does not look in the index in a store that never made a piece, and a pending version of a dirty hour is in no row (D163). (4) The test switch and the variables are gone; `SCAN_SEARCH` stays for tests (D160). (5) The compare of check 5 leaves the text terms and the piece fields of a document with a pointer out (D161). (6) `model_rebuild` compares at least 30 documents with pieces (80 before): a rebuilt hour is PLAIN (D165). (7) Added, not in the design: the hook `testing::REBUILD_CACHE` (the cache sizes of 5.1 in the stress run), `MAGPIE_BENCH_RUNS` (a check of answers only), the writer's counts in the bench results, the read measure `tests/real_reads.rs`.

**Found on the way, not of this change.** (1) The model test found a fault of the copy order (seed 5013, pieces on and off): two copies of a root span with one start and other names; `root: {name}` takes the least copy, a root filter that needs the spans takes any copy. It is item 33 of ANU-81 (gate T); the ignored test `copies.rs` `a_root_filter_takes_the_least_copy_of_the_root` shows it; the model's generator keeps one name for two roots with one start (D166). (2) `a_panic_in_a_rebuild` failed once with "another writer has this store open": the test's own thread held a clone of the store; fixed in the test. (3) `magpie-stress bigtrace` overwrites the tracked `results/stress-bigtrace.json` (put back; written in `stress/AGENTS.md`).

**Limits.** One machine, busy with other runs: nothing here is timed, and no time in a result file of this section is a result. The loads of the bench write each trace new and whole, in trace order for the real sets (in random time order for `small` and `heavy`, F28); only the extra loads of `small` and `heavy` update spans, and they ran in a new process, where no trace shares. A live service whose traces leave the writer's cache or come back after a restart writes their later texts whole (the counts "the trace does not share": 0.27 to 0.91% of the text bytes here). The read counts are from 1,000 spans and 20 pages per set; the blocks unpacked follow the rule of a fresh write, not the blocks on disk. The scan peaks are of one count at a time with nothing else in the process. `real-swe-smith-full-history` is made from `real-swe-smith` (a transform, not a recorded data set). The query examples of the packages have no text long enough to be cut. Not measured: `magpie-scale segments` after the live scenario and after an import, the cost of the missing rule 2 of the cut, several scans at once, a text over 4 MiB in a real set. S3 not run (credentials).

**For the main session to time** (on a quiet machine, AC power, back to back, pieces on against off): the loads of `small`, `heavy` and `real-lmcache` and their peak memory (`phys_footprint`); the text queries, which will be much slower with pieces until gate 4 (each part of a text condition reads every text with a pointer: on this busy machine one run of Q8 of `real-lmcache` took about 30 s and Q1 of `heavy` about 80 s; NOT a result); the walk of the candidates of the scan (the review's item 4).

**What is left for gate 3c and after.** Gate 3c: a text that did not change keeps its part (3.6): today every update of a span that others point to is a hard case and rewrites its trace hour whole and PLAIN (in the extra loads: 14,449 and 9,909 hard cases, a tenth of the text bytes); `failed_keep_has_no_side_effects`; "texts kept" in the counts and the model's floors; `kept_owner_at_piece_number_exhaustion` with a kept text in reach; `an_equal_hash_is_not_an_equal_piece` for the hash of a text; the planted bugs of 3c. Before pointers are on by default: the fast search (gate 4; and check 3 of 12.1, the fast search against the scan), gate 5 (`the_limit_counts_all_patterns`), the scan budget of D157 (gate 6; the real peaks above: 23 to 39 MB for one count), the size of W (35 MB on `small`, 303 MB on `heavy`: the shared W of section 14 is the remedy to weigh), and the timed runs above.

**The timed loads (2026-12-03; `results/anu72-step3/timed-3b2/`: `plan.txt`, `run.log`, `table.md`, each load's `ingest.json`, round 3's `answers.json`; script `results/anu72-step3/timed-3b2.sh`, report `report-3b2.py`).** `main` at `890500b`, one build, pieces off against on back to back in each round (the order flips each round), 3 rounds, AC power, no build, test or other agent during the run (`builds=0` on every START line). Only the load is timed (`magpie-bench ingest`: open, every span, commit, close with its merges, then a read-only open that asserts the span count); its own process gives `ingest_seconds` and `peak_rss_bytes`. In round 3, after each timed load and in another process, the store answered Q1 to Q8 (and for `small` and `heavy` the extra load and Q12 to Q23) once: every answer right, in all six stores. Each data set stored the same span count in every load. (A first version of the script timed `bench/magpie/run.sh`, which also runs every query 8 times; with pieces on one load of `heavy` ran for more than 44 minutes because a text query reads every span with a pointer: stopped, no result kept.)

| Data set | Spans | Off, s | On, s | On / off, load (median, best to worst) | Off peak, MiB | On peak, MiB | On / off, peak |
|---|---|---|---|---|---|---|---|
| `small` | 809,982 | 16.21 to 17.50 | 18.45 to 19.71 | 1.103 (1.054 to 1.216) | 1,185 to 1,198 | 1,358 to 1,371 | 1.153 |
| `heavy` | 126,502 | 47.71 to 47.80 | 80.35 to 85.78 | **1.694** (1.681 to 1.798) | 870 to 880 | 929 to 933 | 1.068 |
| `real-lmcache` | 48,034 | 17.36 to 17.42 | 45.01 to 45.26 | **2.598** (2.593 to 2.599) | 745 to 778 | 376 to 380 | 0.505 |

**The stop rule of change 3b-2 is hit** (a load more than 20% slower): `heavy` 1.69 and `real-lmcache` 2.60 times the load with pieces off. Peak memory is in the rule (at most 1.153; `real-lmcache` needs half). The loss grows with the share of repeats (`small` has few, `real-lmcache` 96%): the work of a text with pointers costs more than the bytes it saves. The cause is NOT measured yet (D167): a profile of the load comes first, then the remedy, then this timed run again. Limits: one machine, one session, 3 rounds; the load only (the queries with pieces on are slow until gate 4, F68 above).

## F69. Pieces: why a load with pieces on was slow (D167), and the remedy inside the writer (D170 to D173)

**Status: CAUSE FOUND and REMEDY BUILT; NOT TIMED** (the main session runs `results/anu72-step3/timed-3b2.sh` on a quiet machine). Date: 2026-12-03. Base: `main` at `b22bf10` (F68 with its timed loads, D167). Branch `t3/piece-resolver-reads`. Every time in this section is DIRECTION ONLY: during this work other agents kept the load average of the machine between 10 and 35.

**In plain words.** With pieces on, a load was 1.1 to 2.6 times as long. The cause is one thread. The writer of the store plans each long text one after the other, and for each text with a pointer it read every word of the whole text again to make the word list W and the stitches. An agent sends its whole history in every call, so the writer read the history again in every call. With pieces off the same words are read once, by the index of Tantivy, on its own thread. Now the writer reads each piece's words once in a batch and builds W from those. The plan is the same, text for text; only the work is less.

**The profile before the change** (`results/anu72-step3/profile-d170/before.json`; `sample <pid>` of `magpie-bench ingest`, code of `b22bf10`, load average about 2.8; busy seconds of each thread by the innermost named stage of its stack: D173).

| Stage (busy seconds; direction only) | `real-lmcache` off | on | `heavy` off | on |
|---|---:|---:|---:|---:|
| tantivy: index thread | 17.2 | 5.9 | 47.5 | 43.0 |
| writer: plan, word sets of W (BTreeSet<&str>, memcmp) | 0.0 | 13.9 | 0.0 | 23.7 |
| writer: plan, rest (the identity walk, the stitch filter, sets) | 0.0 | 11.7 | 0.0 | 22.0 |
| other threads (the doc store compressor) | 3.5 | 1.3 | 21.4 | 18.3 |
| tantivy: merge threads | 2.6 | 1.1 | 19.9 | 17.5 |
| caller: cut (tokenize, piece ends) | 0.0 | 7.0 | 0.0 | 13.4 |
| writer: plan, tokenize the text again for W and the stitches | 0.0 | 8.1 | 0.0 | 9.8 |
| writer: plan, a String for every word, and its free | 0.0 | 6.2 | 0.0 | 7.5 |
| tantivy: segment updater | 1.0 | 1.1 | 2.8 | 3.1 |
| caller: other | 0.4 | 0.8 | 0.8 | 2.1 |
| caller: hash of pieces | 0.0 | 1.0 | 0.0 | 1.9 |
| writer: put_texts | 0.0 | 0.8 | 0.0 | 1.5 |
| caller: log record (the spool of Durability::None with pieces) | 0.0 | 1.4 | 0.0 | 1.5 |
| writer: apply, rest | 0.0 | 0.6 | 0.1 | 1.0 |
| caller: parse JSON (the bench) | 0.9 | 1.0 | 0.7 | 0.6 |
| writer: commit | 0.1 | 0.1 | 0.2 | 0.3 |
| caller: to_doc, rest | 0.1 | 0.1 | 0.3 | 0.3 |
| caller: prepare_spans, rest | 0.0 | 0.0 | 0.1 | 0.1 |
| **the load (wall, s)** | 18.4 | 49.5 | 52.2 | 90.4 |


What it says:
- With pieces OFF the main thread waits in `commit` 89% of the load, for the one index thread of Tantivy (`indexing_threads` is 1): the index thread is the critical path (17.2 s busy of a load of 18.4 s on `real-lmcache`, 47.5 of 52.2 on `heavy`).
- With pieces ON the main thread waits 76% of the load for the WRITER thread, which is busy 41.4 of 49.5 s (`real-lmcache`) and 65.9 of 90.4 s (`heavy`): the writer is the new critical path. Of its busy time, `plan::plan` is 96%: the sets of words of W (`BTreeSet<&str>` with a `memcmp` for each compare: 13.9 s on `real-lmcache`), the rest of the plan (11.7 s: the walk to find the same piece again in a text, O(pieces²); a filter of all words of the text for each stitch, O(seams x words)), the tokenizer run again on the whole text (8.1 s), a `String` for every word and its free (6.2 s).
- The share of the difference (on minus off: 31.1 s on `real-lmcache`, 38.3 s on `heavy`): the critical path moved from the index thread (17.2 s) to the writer (41.4 s), and the plan is 39.9 s of the writer: all of the difference is the plan. On `heavy` the plan is 63.0 s of the writer's 65.9 s, against the 47.5 s of the index thread with pieces off.
- Everything else costs less or a little: the cut and the hash on the caller's thread (8.0 s and 15.3 s, in parallel with the writer), the spool record of `Durability::None` with pieces (1.4 s), the index thread itself (5.9 s on, 17.2 s off: it indexes the own text only).
- The merges and the close: the same segments and the same commits on and off (8, 11 and 3 segments; 64, 25 and 17 commits in the timed loads); the merge threads were busy less with pieces on (`real-lmcache` 1.1 against 2.6 s, `heavy` 17.5 against 19.9 s), because there is less text in the index. On `small` (few repeats) the index thread does more with pieces on (the piece columns, W, the stitches: about +16% of its CPU in the runs below) and its timed load was 1.10, in the rule.

**The remedy (D170), inside the writer, the plans unchanged.** `plan::BatchWords`: for each piece number that a text of the batch has, its distinct words as ids and the words of its first and last 8 positions, made once in the batch from the piece's bytes (a piece ends between two words: its words alone are the words of the text there). W is the union of the word ids of the pointer pieces that no own piece has, one mark for each text, in the order the words come (the field keeps doc ids only: no sort). A stitch takes the edge words of the two pieces of its seam. The same piece again in a text is found by a map of identities. The cache is dropped with the batch and emptied before a text when it holds 4 Mi distinct words (never in the middle of a text): a count, not a byte budget (Limits). The word sets use the keyed SipHash of std (D172: the words come from clients). One difference, an accepted probabilistic limit (D171): the cache keeps the words of a piece number from the first incoming text of the batch that has it, not from the owner, so two pieces with one identity and other bytes give W and the stitches the words of the first of them. A natural collision has a chance of about 2^-128 under the assumptions of the hash; a forced one already breaks byte equality in 3b-2 (the pointer reads back as the owner's bytes), and then I1 to I3 and the rule of W do not hold: the fast search of gate 4 must not assume they do in that case.

**The same plans, proved.** `plan::tests::the_plan_is_the_reference` runs the plan of 3b-2 (`plan_reference`, kept in the tests) and the new plan on two tables that get the same texts in the same order, 40 seeds of 6 batches: histories sent again, a block twice, an input that is an output, the same piece again, texts cut by hand into pieces of 300 bytes with colliding identities (842 hits with other bytes), two hours, a dirty hour, the stop place, a small cache. Every plan (W as a set of words) and every table after each text is the same. Planted bugs of the new code (`results/planted-bugs-anu72-step3.jsonl`, step "D170 faster plan", `results/anu72-step3/plant-d170.py`, runs `unit`, `pointers`, `model_cut`): 8, all caught; bug 7 of round 1 (one stamp for the own words and for W) was not caught because it is no bug: the code was made one mark for each text, and bug 7 became a mark that is not new for a text, caught in round 2. The review of this change found that bug 3 of the script no longer applied to the one-mark code (its code string was gone): bug 3 is now the own words with no mark, and round 3 ran all 8 again at `3ddaf3d`: all caught, the code put back passed.

**After the change (direction only).** CPU seconds of each thread (`runcpu.sh`: `proc_pidinfo` for the named threads, `/usr/bin/time -l` for the process; "index and merges" is the rest), the code of `b22bf10` ("before") and of now ("after") with pieces on, and pieces off, one after the other, at a load average of 20 to 35:

| Data set | Form | CPU s, process | caller (main) | writer | index and merges (the rest) |
|---|---|---:|---:|---:|---:|
| `real-lmcache` | off | 38.8 | 2.1 | 0.1 | 32.2 + merges 3.2 |
| | before (on, `b22bf10`) | 95.6 | 15.3 | **64.7** | 13.6 + 1.7 |
| | after (on, now) | 30.8 | 15.2 | **4.1** | 9.0 + 1.9 |
| `heavy` | off | 169.3 | 2.5 | 0.5 | 140.3 + 25.3 |
| | before | 250.8 | 25.2 | **93.0** | 112.5 + 19.6 |
| | after | 195.0 | 25.9 | **26.3** | 112.4 + 29.5 |
| `small` | off | 50.6 | 1.9 | 1.9 | 34.2 + 11.8 |
| | before | 68.9 | 6.5 | 10.6 | 39.8 + 11.2 |
| | after | 84.5 | 7.4 | 9.5 | 43.9 + 23.2 |


The writer is no longer the longest thread on `real-lmcache` (64.7 to 4.1 s) and on `heavy` (93.0 to 26.3 s); with pieces on the index thread there does less than with pieces off. On `small` the writer's CPU is mostly a spin of the full channel to the index thread (`cthread_yield` under `add_document`): it waits for Tantivy, as with pieces off.

The loads, wall time, in two rounds back to back (`/tmp/prof/dir.sh`; load average at each start): `real-lmcache` off 87.7 s (11.8), before 128.5 (19.2), after 73.0 (9.9); again after 13.8 (8.7), off 17.3 (7.2), before 59.2 (6.2). `small` off 18.2 (4.4), before 20.0 (4.0), after 19.8 (3.9). `heavy` off 206.6 (8.8) and 198.4 (3.4), before 108.9 (5.5) and 105.7 (10.3), after 53.6 (4.5) and 48.0 (3.6). These do NOT compare: `heavy` with pieces off took 198 to 243 s this afternoon (243 s also with the binary of `b22bf10`, 122 s of CPU) against 47.7 s in the timed loads of F68. With pieces off the load waits for one index thread, and one thread is what other agents' work slows most. What does compare is the critical path by CPU above: after the change the longest thread of a load with pieces on is shorter than the index thread of the load with pieces off on `real-lmcache` (the caller, 15.2 s against 32.2) and on `heavy` (the index thread, 112.4 against 140.3 s); on `small` the index thread does more with pieces on (the timed load of F68 was 1.10, in the rule). The timed run decides.

**The store bytes again** (`results/anu72-step3/disk-d170.sh`: a load with pieces on of each data set on the new code, `disk::parts`; `disk-parts-d170-<set>-on.json`): **the same on all seven** by every part that pieces make or change: W, the stitches, `r_piece`, the piece columns, the text index and the stored documents are equal to the byte with the loads of F68 (`disk-table-d170.json`); the files of the span index are equal in size, kind for kind. The whole store moved by -8,692 to +7,595 bytes (`small` +7,595, the others smaller), all in the traces index and the commit records: the noise of two loads of the same code (`small` with pieces off moved 13 KB between the rounds of the timed loads of F68). The export with pieces on is the same as with pieces off on `small` and `real-lmcache` (`same-export-d170-<set>.json`: 0 places that differ).

**Suites.** `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 27 test binaries, 322 passed, 0 failed, 16 ignored (one more than F68: the test of the same plans); the same with `--features pieces-default`: 322 passed. `cargo test --release -p magpie-server`: 66 passed, plain and with `--features magpiedb/pieces-default`. `tests/model.rs` alone: 21 passed. The planted bugs above. `python3 docs/agents/check-split.py`: pass.

**Limits.** One machine, shared with other agents during the whole work: the profiles before the change are of a load average of about 2.8, the runs after it of 10 to 35, so no time here compares to the timed loads of F68. The raw sample files of the first profile were overwritten by a later run with the same file names (`before.json` holds the numbers the parser printed then). The CPU per thread of the short-lived index threads of Tantivy is the rest of the process's CPU, not read per thread. The memory of the new cache is NOT bounded in bytes (the review of D170, Codex Astra, 2026-12-03): its threshold is a count of distinct words, one text can pass it, and a batch with few distinct words keeps piece records without reaching it; the review counted 629 MB of live allocations of the cache for one synthetic text of 30 MB with five million distinct words, and 616 MB over 31 texts of 1.2 MB (37 MB of text); after an error inside `apply` the cache of that batch stays until the store is closed. It is on the list of memory bounds of D157 for gate 6 (a budget of bytes, or a written limit for one text, with the allocations of a whole store measured). Not measured on a real store. The cache lives for one batch: a client that sends one span in each write call (a live service) gets no reuse, and its writer still reads the history of a trace again in each later batch: this work proves the bulk load, not a live one.

**What is next if the timed run is still over 1.20.** On `real-lmcache` the caller's thread is now the longest (the cut and the hash of every long text: 15 s of CPU in the runs above, against the index thread's 32 s with pieces off): the cut tokenizes every text, as the plan did. On `heavy` the index thread indexes W (all words of a history that the own text does not have, again in every call of the trace): a W shared by the spans of an hour (design, section 14) is a change of the design, not of the writer, and would be asked first. On `small` the extra work of the index thread is the piece columns and W.

**The timed loads after the remedy (2026-12-03; `results/anu72-step3/timed-3b2-after-d170/`, the same script `results/anu72-step3/timed-3b2.sh` and report as F68's).** `main` at `1cd0e09` (this remedy and schema 12), pieces off against on, 3 rounds, order flipped each round, AC power, no build, test or other agent (`builds=0` on every START line); all 18 loads ended with 0, every data set stored the same spans in each load, every answer of round 3 right (Q1 to Q8; Q12 to Q23 for `small` and `heavy`).

| Data set | Spans | On / off, load (median, best to worst) | before the remedy (F68) | On / off, peak |
|---|---|---|---|---|
| `small` | 809,982 | 1.128 (1.069 to 1.257) | 1.103 | 1.148 |
| `heavy` | 126,502 | **0.986** (0.984 to 1.031) | 1.694 | 1.155 |
| `real-lmcache` | 48,034 | **0.790** (0.758 to 0.818) | 2.598 | 0.547 |

**What is decided.** Every load is under the stop rule of change 3b-2 (1.20 time, 1.25 peak) by the median: **D167 is closed.** With pieces on, `real-lmcache` loads 21% faster than with pieces off and needs about half the memory; `heavy` loads at the same speed. `small` (few repeats) stays about 13% slower (one round at 1.257: read with care; its extra work is in Tantivy: the piece columns and W). Limits: one machine, one session, 3 rounds; batch loads only (a live service that sends one span per write still reads its history again for each call: F69, limits).

## F70. Pieces, build step 3, gate 4: the fast search. Every answer is the answer of the scan and of pieces off; where a call holds its history most phrases are faster, elsewhere most kinds take 1 to 2.5 times as long, but a phrase next to a trace id takes up to 13 times and a long phrase on the full history up to 4.9 (rough clocks): the stop rule of gate 4 is hit (D187)

**Status: BUILT, TESTED and COUNTED. Not timed** (rough clocks of a busy machine only, for a direction; the main session times on a quiet machine). Date: 2026-12-03. Base: `main` at `b22bf10`. Design: `docs/DESIGN-PIECES.md` version 7, 6.1 to 6.4, 6.7 points 1 to 4 and 8, "Gate 4". Decisions D180 to D187. One machine (macOS, Apple silicon, AC power), busy with other runs (another builder's loads, and the planted bugs of this gate in three copies).

**In plain words.** With pieces on, a span keeps only the number of a piece that an earlier span of its trace holds. Until now a text search read EVERY such span whole (the scan: about 80 s for one query on `heavy`). The fast search answers from the word lists: a word from the list of the text and the list of the words of the pointer pieces (W); a phrase from the matches in the texts that own pieces (A and B), the stitches at the seams (C), and for a long phrase a test of each remaining span by the places of its words in the owners (D). The scan stays as the reference and as the way out when the reader budget (64 MiB a store) has no room. No answer differed from pieces off or from the scan, on any test or real store.

**No format change.** `SCHEMA_VERSION` stays 11: the fast search reads the fields of pieces that the writer of 3b-2 fills. A store with no pieces enters none of it (D151, D180): its segments have no recipe, and the fast weight is not even made (`ScanWeight::fast`); the text conditions go last in the AND for every store (D181), which changes no answer.

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The choice of a segment | `scan.rs` `ScanWeight::answer` | No recipe in the field: today's query. The test switch: the scan. Else the fast search; no room, or a `contains` / `prefix` of several words (gate 5): the scan of the candidates |
| `Word`, `Within` | `fast.rs` | One word: its list in the text field OR in W (I2). `contains` / `prefix` of one word: the pattern of `contains.rs` walks the text field's word list, a look-up in W for each word that matches, and the words that only W has (a part of the reader state, sorted: a `prefix` tests only its range) |
| The phrase: A and B | `fast.rs` `cell`, `matches_in` | One match pass for each segment and field of a query (a matcher with positions: each word at its offset, as `PhraseQuery::new_with_offset`): its live spans are A; for the spans that own pieces, the own runs `lo ..= hi` of each match, then the list `r_piece = lo` of the target and its recipe (B). The cells belong to the part, shared by the input and the output search (D185) |
| C | `fast.rs` | Today's phrase query on `x_in` / `x_out`, for 9 positions or fewer |
| D | `fast.rs` `long`, `over_a_stitch`, `anchor_index`, `holds` | 10 positions or more: spans with a pointer that are no answer yet and have every word in their own text or W (lists opened while candidates are left); then only those whose stitches hold a window of the phrase around one of its offsets (a match that A and B miss goes over a seam, and the span has its stitch); then the test of the recipe by an index of the pieces of the trace hour that hold the anchor word, walking to the neighbour pieces only around a hit (D186). The owners from the map of the trace hour (D182: no state "in order") |
| The reader state and its budget | `fast.rs` `ReaderState` (in `ScanState`) | 64 MiB a store, a cache of parts by segment (the first part: the range of owned numbers from every value, the pointed range, has W, has stitches; the bits of the pointed numbers; the words that only W has). Reserved BEFORE allocation, for capacities; a part counted until its last holder drops it; a search keeps its cells and the work of D within 16 MiB; no room: the parts nobody holds go, then the target is scanned; nothing waits for room (D183, D184) |
| The columns once a query | `fast.rs` `Cols` | `p`, `o`, `r`, `started_at`, `trace_id` of a segment opened once for a query |
| Test hooks | `testing::state_budget`, `search_budget`, `state_used`, `state_parts`, `fast_hold`, `fast_counts`, `FAST_DONE`, `FAST_NAMES` (15) | |
| The measure | `tests/real_search.rs` (ignored), `results/anu72-step3/search-gate4.sh`, `search-gate4-table.py` | Below |

**What the profiles found** (on the real stores, `sample` of `SEARCH_LOOP`; each fix kept every answer, the model test and `tests/fast.rs` checked it). (1) A by Tantivy's `PhraseQuery` and the cells matched each own text twice, and the input and output search each made the cells of both fields: one pass for each segment and field (D185). (2) D opened a column again for each owner: most of its time was reading the headers of column blocks; the columns are opened once a query, a trace id read once a trace. (3) D placed every piece of every recipe: on `real-lmcache`, where a recipe is the whole history, a long phrase inside a piece took 3.3 times pieces off with 0 answers in 12,324 tests; the anchor index made it 0.6 (D186). (4) On `real-lmcache-new` a 16-word phrase had 566 candidates per run and none was an answer (87 ms against 0.5 ms): the filter by the stitches leaves none of them. A first try of (4), reading every word of the phrase in every owner of the trace hour, made it 1.9 s and was dropped.

**A bug found on a real store, fixed with a test that failed first.** `Within` read the list of W with a reader of blocks made for the list of the text field (which keeps frequencies): a list of more than 128 spans ended in a panic of Tantivy (`skip.rs`: index out of bounds) on `real-lmcache-new`. `within_reads_the_lists_of_the_text_and_of_w` failed with that panic, and passes with one reader for each list.

**Tests.** On `main` the tests of this gate do not compile (the hooks are new); each test below fails without the code it names, and the planted bugs show which test holds which rule.

| Test | Where | What it holds |
|---|---|---|
| Check 3 of 12.1 | `tests/model.rs` (`check_scan` in `check_state`, every case of every model test) | Every text query of every case two times: the fast search, then the scan; both against the reference. `model_cut` makes phrases of exactly 9 positions over a cut, of 10 to 24 over one cut and over two cuts (`Gen::r5`, its own random numbers), and has floors on `FAST_NAMES` (segments answered by kind, spans tested by D and found, answers only in a stitch) |
| `the_fast_search_answers_as_the_scan_and_the_control` | `tests/fast.rs` | Every kind, also on 4 search threads; no fall-back; the control (pieces off) never entered the fast search and holds nothing of its budget |
| `a_pointer_text_with_an_empty_w` | `tests/fast.rs` | A span with a pointer and an empty W, alone in its segment (no words field at all): D tests it, C finds it |
| `dead_owners_and_dead_pointers` | `tests/fast.rs` | A dead and a live owner of the same numbers, a span with pointers written again (its old version dead in a segment with a recipe), a deleted trace; after a purge |
| `merges_that_change_the_order` | `tests/fast.rs` | 10 commits that start earlier each time, merged at `close`: the numbers are not in the order of the documents |
| `a_filter_that_picks_few_spans_next_to_the_text` | `tests/fast.rs` | A trace id next to the text: the fast search runs only in the segment of the trace (the text goes last) |
| `two_searches_under_one_budget` | `tests/fast.rs` | Two searches held on two segments, a third with room for little more: what is allocated (capacities) never passes the budget, the count is the sum of what is alive, each reservation covers its allocation, the answers are the control's |
| `a_source_segment_over_the_budget` | `tests/fast.rs` | The cell of Y alone over the budget: X falls back and the scan reads X's texts only, nothing waits |
| `compressed_dictionary_reservation_counts_live_capacity` | `tests/fast.rs` | 1,000 words of 204 bytes with one start of 200 bytes, only in W of a segment: the list of words reserves at least what it allocated (about 200 KB; on disk the start is kept once) |
| `a_query_that_falls_back_after_it_filled_cells` | `tests/fast.rs` | Cells made, then the work of D has no room in its search: the segment falls back, the scan takes the lock at once, the query ends with the control's answer; an export made before a commit reads its own commit |
| `a_lease_over_a_commit_that_replaces_the_searcher` | `tests/fast.rs` | A held search keeps its parts counted while a commit and a purge replace its segments and a new search makes its own; it answers for its own commit; then the old parts go |
| `parallel_segment_fallback_releases_query_leases` | `tests/fast.rs` (the form of gate 4; its 3b-1 form in `tests/owners.rs` forces the scan with a budget of one byte) | 5 segments on 4 search threads, each fills cells and falls back: the query ends, one batch of the scan at a time |
| `a_phrase_of_10_positions_is_not_looked_for_in_the_stitches` | `tests/fast.rs` | A phrase of 18 positions whose first and last words are the last word of one stitch and the first of the next (17 positions apart): no answer |
| `escape_variants_at_one_position_with_pointers` | `tests/fast.rs` | Two words at one position over texts with pointers |
| `within_reads_the_lists_of_the_text_and_of_w` | `tests/fast.rs` | The bug above (failed first with Tantivy's panic) |
| `an_owner_text_of_two_runs`, `d_tests_every_word_of_the_phrase`, `a_word_in_every_span`, `an_owner_with_a_gap` | `tests/fast.rs` | Added for planted bugs that passed every test before (E7, E14; E15, E17; G14; E23): each failed with its bug and passes without it |
| The scan tests of 3b-1 (`scan_batches_are_closed_by_text_bytes`, `scan_workspace_larger_than_budget`, `parallel_segment_fallback_releases_query_leases`, `a_waiting_scan_gets_its_turn`; `pointer_only_refund_policy`, `the_scan_reads_each_cut_text_whole`) | `tests/owners.rs`, `tests/pieces.rs` | They force the scan with a budget of one byte (every kind then falls back), or count that the fast search reads no text |

**Planted bugs** (`results/planted-bugs-anu72-step3.jsonl`, `"step": "gate 4"`; `results/anu72-step3/plant-gate4.py`, in three scratch copies; the runs `fast` (`tests/fast.rs`), `model` (`model_cut`), `pointers`, `pieces`; code `122d805`, and E7 and G11 again on `d00b713` after their tests were made to hold them). G1 to G14: the list of the design for gate 4 (and G14 for the rule of every span of `Word`); E1 to E27: the bugs of bench step 1e whose rule is in the store's code (`fast.rs`, and the stitches and ends in `plan.rs`); F1, F2: the filter by the stitches; V1, V2: variants that must pass. **38 bugs planted, 38 caught** (36 on `122d805`, E7 and G11 on `d00b713`); 5 rows have no code to plant into; V1 and V2 pass. Seven bugs passed every test at first and each got a test that fails with it (E7, E14: an owner of two runs; E15, E17: D tests every word; E23: an owner with a gap; G11: a third search with no room; G14: a word in every span), on the code of the earlier rounds.

| # | Bug | Caught by |
|---|---|---|
| G1 | a dead document is given as an answer | not planted: no code: every reader of an answer skips a deleted document itself (Tantivy's collectors and the count of a union by the alive bit set of the segment, `export::open_segment`, `store::each_live`), and A, B, C and D take live spans only; the count by the lengths of two lists (`Word`) was never reached (a text is a union of its input and output search, whose count Tantivy makes) and is gone |
| G2 | the state of a merged segment says in order when it is not | not planted: no code: the store has no state 'in order' (D182): D finds the owner of a piece in the map of its trace and hour, never by a binary search in a segment |
| G3 | the largest end of a run is taken from the column header: the largest start of the header is taken as the end of the numbers a segment owns | fast: `dead_owners_and_dead_pointers`; model: `model_cut`; pointers: `two_copies_of_one_span_id_and_an_upsert` |
| G4 | the bits of a new segment are not made: the bits of the numbers that the first segment points to are taken for every segment | fast: `a_lease_over_a_commit_that_replaces_the_searcher`, `the_fast_search_answers_as_the_scan_and_the_control`, `two_searches_under_one_budget`; model: `model_cut`; pointers: `a_chat_reads_back_and_holds_the_invariants` |
| G5 | C is asked for a phrase of 10 positions (and more) | fast: `a_phrase_of_10_positions_is_not_looked_for_in_the_stitches`, `an_owner_text_of_two_runs` |
| G6 | `Within` has letters before a prefix | model: `model_cut` |
| G7 | two words at one position are joined into one requirement: one word for each offset of the phrase | model: `model_cut` |
| G8 | a piece number is cut to 32 bits: the list of r_piece of a number that B looks up | pointers: `piece_numbers_above_u32` |
| G9 | a part that does not fit is dropped with no scan: a phrase whose part or cell does not fit answers nothing in its segment | fast: `a_query_that_falls_back_after_it_filled_cells`, `a_source_segment_over_the_budget`, `parallel_segment_fallback_releases_query_leases` |
| G10 | Y is scanned in place of X: a segment that falls back is answered by the scan of another segment of the searcher | fast: `a_source_segment_over_the_budget`, `parallel_segment_fallback_releases_query_leases`; pieces: `the_scan_reads_each_cut_text_whole` |
| G11 | a part that the cache dropped is no longer counted while a query holds it: the cache drops held parts too, and takes their bytes off the count | NOT CAUGHT on 122d805; see the row run again |
| G12 | the words list reserves the bytes of the word list on disk: once, 4 bytes a word of the words field, and nothing as the list grows | fast: `compressed_dictionary_reservation_counts_live_capacity` |
| G13 | a query waits while it holds cells: with no room in its search it waits (90 s) for room | fast: `a_query_that_falls_back_after_it_filled_cells`, `parallel_segment_fallback_releases_query_leases` |
| G14 | the rule of every span of `Word` takes the lengths of the two lists as every span when they are one short | fast: `a_word_in_every_span`, `dead_owners_and_dead_pointers`; model: `model_cut`; pointers: `crossing_trace_cache_limit` |
| E1 | 1e-no-search-in-the-stitches | fast: `a_phrase_of_10_positions_is_not_looked_for_in_the_stitches`, `a_pointer_text_with_an_empty_w`, `two_searches_under_one_budget`; model: `model_cut`; pointers: `two_owners_with_numbers_that_follow_each_other` |
| E2 | 1e-stitches-of-the-input-only | model: `model_cut` |
| E3 | 1e-pieces-of-a-match-in-the-input-only: B reads the cells of the input of each segment Y only | model: `model_cut` |
| E4 | 1e-match-in-its-first-piece: a match of a cell is the first piece it lies in | fast: `dead_owners_and_dead_pointers`; model: `model_cut` |
| E5 | 1e-pieces-of-the-span-s-segment: B looks for the matches of the target segment only | fast: `an_owner_with_a_gap`, `dead_owners_and_dead_pointers`; model: `model_cut`; pointers: `a_long_live_run_and_a_dead_run_with_a_larger_start`, `two_copies_of_one_span_id_and_an_upsert` |
| E6 | 1e-a-match-by-its-first-piece: B takes a span whose recipe names the first piece of the match | fast: `dead_owners_and_dead_pointers`; model: `model_cut` |
| E7 | 1e-owner-bit-by-the-first-piece: the numbers a segment owns are taken from the first piece of each run | NOT CAUGHT on 122d805; see the row run again |
| E8 | 1e-short-search-for-long-phrases: a phrase of 10 positions or more is searched as a short one (C, no D) | fast: `a_phrase_of_10_positions_is_not_looked_for_in_the_stitches`, `a_pointer_text_with_an_empty_w`, `a_query_that_falls_back_after_it_filled_cells` and more; model: `model_cut` |
| E9 | 1e-phrase-first-place-only: a match in an owner is looked for at the first place of its word only | fast: `a_source_segment_over_the_budget`; model: `model_cut` |
| E10 | 1e-candidates-input-only: D tests the input only | model: `model_cut` |
| E11 | 1e-candidates-own-only (and 1e-lead-own-only): a candidate of D needs every word in its own text (W is not looked at) | fast: `a_query_that_falls_back_after_it_filled_cells`, `an_owner_text_of_two_runs`, `d_tests_every_word_of_the_phrase` and more; model: `model_cut` |
| E12 | 1e-candidate-needs-a-word-in-w: a segment with no words field has no candidate of D | fast: `a_pointer_text_with_an_empty_w`; model: `model_cut` |
| E13 | 1e-owners-in-the-span-s-segment (as: the map of owners of D reads one segment, the first) | fast: `a_pointer_text_with_an_empty_w`, `d_tests_every_word_of_the_phrase`, `dead_owners_and_dead_pointers` and more; model: `model_cut` |
| E14 | 1e-owners-of-the-first-run: the map of owners of D has the first run of each text | fast: `an_owner_text_of_two_runs` |
| E15 | 1e-no-test-before-the-anchor: D does not test the words before the anchor | fast: `d_tests_every_word_of_the_phrase` |
| E16 | anchor-border-early: the index of D takes a place of the anchor at the last position of a piece as a place in the next piece | model: `model_cut` |
| E17 | anchor-no-own-words: D does not test the words in the piece of the anchor | fast: `d_tests_every_word_of_the_phrase` |
| E18 | no-run-border: D reads the first run of a recipe only | fast: `a_pointer_text_with_an_empty_w`, `an_owner_text_of_two_runs`, `d_tests_every_word_of_the_phrase` and more; model: `model_cut` |
| E19 | no-middle: the walk of D does not go over a whole piece (forward) | model: `model_cut` |
| E20 | 1e-stitch-of-seven: a stitch holds 7 positions on each side | fast: `the_fast_search_answers_as_the_scan_and_the_control`; model: `model_cut` |
| E21 | 1e-no-stitch-after-a-pointer: a seam after a pointer piece gets no stitch | fast: `the_fast_search_answers_as_the_scan_and_the_control`, `two_searches_under_one_budget`; model: `model_cut`; pointers: `a_batch_with_a_pointer_another_trace_and_an_owner_update`, `a_chat_reads_back_and_holds_the_invariants`, `an_own_only_text_in_a_new_order` and more |
| E22 | 1e-stitches-with-no-gap: the slots of the stitches are 16 positions apart (two stitches touch) | fast: `the_fast_search_answers_as_the_scan_and_the_control`; model: `model_cut`; pointers: `a_chat_reads_back_and_holds_the_invariants`, `a_stored_preview_after_an_own_han_start`, `an_own_only_text_in_a_new_order` and more |
| E23 | stay-table-without-gaps: the ends of the own pieces (o_in, o_out) leave out the gap | fast: `an_owner_with_a_gap` |
| E24 | 1e-seam-by-the-numbers-only: two pointers whose numbers follow each other are glued, with no look at GLUED | pointers: `two_owners_with_numbers_that_follow_each_other` |
| E25 | 1e-stitch-from-its-first-word | not planted: no code: the store's stitch takes words by their positions (plan.rs), never from the first word of a piece |
| E26 | stay-output-numbers-from-first | not planted: no code: the store has one counter of numbers for both texts of a span (plan.rs `next`), no number of the output from the first of the input |
| E27 | 1e-variant-owner-lists, 1e-anchor-in-the-first-trace-only, 1e-anchor-of-a-trace-in-one-segment | not planted: no code: the store's D reads the anchor in the owners of each candidate's own recipe (no list of a trace, no walk of the anchor by trace); E13 and E14 plant the owners of D |
| F1 | the filter of D by the stitches takes a window of 9 positions after the seam (a stitch holds 8) | fast: `the_fast_search_answers_as_the_scan_and_the_control`; model: `model_cut` |
| F2 | the filter of D by the stitches puts the middle of a slot one position off | fast: `a_pointer_text_with_an_empty_w`, `a_query_that_falls_back_after_it_filled_cells`, `an_owner_text_of_two_runs` and more; model: `model_cut` |
| V1 | MUST PASS: D tests every span with a pointer that has the rarest word of the phrase, with no filter by the other words (1e-long-phrase-tests-every-candidate) | passes, as it must |
| V2 | MUST PASS: D tests its candidates with no filter by the stitches (slower, the same answers) | passes, as it must |

**The measure on the seven data sets** (`results/anu72-step3/search-gate4-<set>.json`, by `search-gate4.sh`: each set loaded by `magpie-bench ingest` with pieces off and on, the default doc store, then `tests/real_search.rs` on the two stores opened read-only; code `122d805`; the result files hold kinds, word counts, span counts and times, never a text). For each set 146 queries: 12 of each kind, made at random from the texts of the store with pieces off (the cut of the store says where a piece ends), and 2 `contains` of several words (gate 5: the scan). Each query: its count, its 50 newest spans and its count on 4 search threads on both stores (the answers compared), then the median of 3 runs of each (1 for the scan kind).

| Data set | spans | segments | queries | answers not the same | segments answered by the fast search | fell back to the scan | answered by the scan (gate 5) | D tested / answers | reader state after the first query, bytes | at the end, bytes |
|---|---|---|---|---|---|---|---|---|---|---|
| `real-lmcache-new` | 48,034 | 3 | 146 | 0 | 8,232 | 0 | 72 | 768 / 768 | 240 | 836,008 |
| `real-wildchat` | 454,445 | 7 | 146 | 0 | 16,620 | 0 | 68 | 24 / 24 | 560 | 120,752 |
| `real-swe-smith` | 341,370 | 4 | 146 | 0 | 10,728 | 0 | 96 | 3,480 / 3,408 | 320 | 2,585,088 |
| `small` | 809,982 | 3 | 146 | 0 | 8,640 | 0 | 72 | 684 / 684 | 240 | 134,248 |
| `real-lmcache` | 48,034 | 11 | 146 | 0 | 26,664 | 0 | 264 | 13,332 / 12,564 | 880 | 818,496 |
| `heavy` | 126,502 | 8 | 146 | 0 | 10,320 | 0 | 96 | 540 / 540 | 640 | 522,640 |
| `real-swe-smith-full-history` | 341,370 | 22 | 146 | 0 | 53,280 | 0 | 528 | 158,556 / 158,136 | 1,760 | 3,635,592 |

- **Every answer is the answer of pieces off: 1,022 queries, 0 differ.** No segment fell back to the scan (the budget had room: at most 3.6 MB of parts in the cache at the end of a set). The scan answered only the `contains` of several words (gate 5). D tested 177,384 spans and 176,124 were answers: the filter by the stitches leaves almost only spans that hold the phrase.

**The direction of the time: pieces on / pieces off, the count / the 50 newest** (sums of the medians of a kind; rough clocks of a busy machine: a direction, NOT a timed result):

| Kind | `real-lmcache-new` | `real-wildchat` | `real-swe-smith` | `small` | `real-lmcache` | `heavy` | `real-swe-smith-full-history` |
|---|---|---|---|---|---|---|---|
| word | 2.47 / 1.13 | 2.43 / 1.03 | 2.49 / 1.25 | 3.66 / 1.07 | 1.83 / 1.39 | 1.63 / 1.11 | 2.54 / 1.12 |
| phrase of 2 to 4 words inside a piece | 1.98 / 1.76 | 2.03 / 1.55 | 1.45 / 1.22 | 1.97 / 1.26 | 0.84 / 0.87 | 0.50 / 0.82 | 0.55 / 0.91 |
| phrase of 2 to 6 words over a cut | 1.90 / 1.42 | 2.11 / 1.62 | 1.74 / 1.33 | 1.80 / 1.25 | 0.97 / 0.91 | 1.54 / 1.40 | 0.57 / 0.89 |
| phrase of 10 to 20 words inside a piece | 1.29 / 1.37 | 3.45 / 2.07 | 3.17 / 1.41 | 1.42 / 1.38 | 1.78 / 1.39 | 1.17 / 0.71 | 0.40 / 0.62 |
| phrase of 10 to 20 words over a cut | 2.92 / 2.39 | 2.71 / 2.06 | 2.31 / 3.20 | 2.64 / 1.56 | 0.32 / 0.32 | 1.35 / 1.61 | 2.93 / 4.93 |
| phrase over two cuts (a whole piece and words on both sides) | 1.16 / 1.03 | 1.68 / 1.15 | 0.96 / 1.59 | 1.73 / 1.66 | 0.03 / 0.03 | 0.56 / 0.99 | 0.05 / 0.07 |
| contains of one word | 0.97 / 1.01 | 1.00 / 1.00 | 0.92 / 0.93 | 1.07 / 1.18 | 0.96 / 0.98 | 0.55 / 0.65 | 0.83 / 0.87 |
| prefix of one word | 1.86 / 1.28 | 1.47 / 1.22 | 1.39 / 1.18 | 1.65 / 1.26 | 1.54 / 1.42 | 1.19 / 1.47 | 1.29 / 1.13 |
| contains of several words (gate 5: the scan) | 99.48 / 74.49 | 17.30 / 21.64 | 144.93 / 208.44 | 461.19 / 1032.92 | 339.77 / 382.02 | 500.47 / 2434.62 | 375.25 / 1783.01 |
| word, with the trace id of its span | 1.25 / 0.98 | 3.69 / 1.11 | 3.50 / 1.08 | 2.70 / 1.36 | 1.90 / 1.15 | 1.47 / 0.97 | 1.68 / 0.89 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 3.21 / 0.65 | 9.58 / 1.75 | 12.99 / 6.51 | 4.42 / 1.51 | 1.17 / 1.08 | 1.41 / 0.96 | 0.96 / 1.15 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 7.48 / 4.84 | 3.54 / 1.35 | 5.97 / 2.55 | 3.50 / 1.56 | 9.78 / 3.65 | 4.08 / 1.60 | 5.73 / 2.52 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 0.99 / 1.46 | 1.52 / 1.18 | 1.65 / 1.52 | 2.44 / 2.31 | 1.03 / 1.47 | 0.85 / 1.10 | 1.10 / 1.13 |

- **Faster or about the same with pieces on**, where a call holds its history: on `real-lmcache` a long phrase over a cut 0.32 and a phrase over two cuts 0.03, short phrases 0.84 to 0.97 (a long phrase inside a piece 1.78); on the full history of `real-swe-smith` every phrase kind 0.05 to 0.91 but the long phrase over a cut (below); on `heavy` 0.50 to 1.61. `contains` of one word: 0.55 to 1.18 everywhere.
- **Slower, small times**: one word 1.6 to 2.5 times on the count (3.7 on `small`), 1.0 to 1.4 on the list; the count is 0.06 to 0.71 ms against 0.02 to 0.28 ms: a count of "input OR output" is Tantivy's union of four lists in place of two. Short phrases where text repeats little (`real-lmcache-new`, `real-wildchat`, `real-swe-smith`, `small`): 1.4 to 2.1 times. Long phrases inside a piece on `real-wildchat` and `real-swe-smith`: 3.45 and 3.17 times on the count, 0.45 to 0.47 ms against 0.13 to 0.15 ms: a fixed cost of a query (one match pass for each segment and field, the term look-ups of D).
- **Above 3 times** (real data): a phrase next to a trace id: the long ones on all seven sets, 3.5 to 9.8 times on the count (1.0 ms against 0.10 ms on `real-lmcache`), the short ones on four, 3.2 to 13.0 times (1.4 ms against 0.11 ms on `real-swe-smith`): the fast search makes the whole answer of a segment, and the filter saves it nothing. A long phrase over a cut on the full history: 2.9 on the count, 4.9 on the list (7.5 ms against 2.6 ms, 5.5 against 1.1), and 3.2 on the list on `real-swe-smith` (1.35 against 0.42 ms). A word next to a trace id: 3.5 to 3.7 on two sets (0.02 to 0.04 ms against 0.01 ms). The long phrases inside a piece of the point above.
- **THE STOP RULE OF GATE 4 IS HIT** (D187): a kind more than 3 times today on real data, and a phrase with a trace id more than 3 times today. As the design says: the search that tests the spans that a filter gives is designed on paper first, and pieces stay off by default. The times are rough; the main session times them on a quiet machine.
- `contains` of several words (gate 5, the scan): 17 to 2,400 times, as expected until gate 5.

**Suites** (this checkout, code `d00b713`; each result read from its log). `cargo check --workspace --all-targets`: 0 warnings. `cargo test --release -p magpiedb -- --test-threads=4`: 339 passed, 0 failed, 17 ignored. The same with `--features pieces-default` (every store of every test makes pointers): 339 passed, 0 failed, 17 ignored. `cargo test --release -p magpie-server`: 66 passed, 0 failed, 9 ignored. `bench/magpie/run.sh dev zstd9-b1048576`, plain and with `PIECES=1` (`MAGPIE_BENCH_RUNS=1`): 22 checks ok, 0 wrong, each (result files outside `results/`). `python3 docs/agents/check-split.py`: pass. Not run for this gate: the Node and Python packages (no change of their code or of the JSON of a query), S3, `magpie-stress` (no change of the write path).

**What differs from the design.** (1) No state "in order" and no binary search for the owner of a piece: D uses the map of the trace hour (D182). (2) A of a phrase is the matcher of the cells, not `PhraseQuery` (D185). (3) D has an index of the anchor per trace hour and a filter by the stitches before it (D186); both come from the bench (`one.rs` `walk`) and from the reasoning of C. (4) The count of a word by the sum of its two lists is not built: a text is a union of its input and output search, and Tantivy counts the union itself (the rule "the two lists cover the segment: every span" is built). (5) The planted bug "a dead document is given as an answer" has no code to plant into (every reader of an answer skips deleted documents). (6) The measure of the first phrase after a merge of the 10 M store, and "segments not in order after the live scenario": not measured (no 10 M store here; no state "in order").

**Limits.** One machine, busy (another builder's loads, three copies running planted bugs): the clocks are a direction, never a timed result. The queries are made from the stores' own texts at random (12 a kind, 2 for the scan of gate 5), so a kind is a mix of common and rare phrases; each ratio is a sum of medians of 3 runs. The trace-id and hour kinds take the trace and hour of the span the query came from. Not measured: the 10 M store, S3, read-only followers under writes, memory of the process (the budget is counted, not the footprint).

**What is left.** Gate 3c (a text that did not change keeps its part) and the profile of the load (D167) are on the writer. Before gate 5 and 6: the search that tests only the spans that a filter gives (D187: on paper first), the fixed cost of a small query (about 0.1 to 0.2 ms on a busy machine: one match pass for each segment and field, the look-ups of D), `contains` and `prefix` of several words (gate 5: today the scan, 15 to 1,000 times pieces off), the scan budget of D157, and the timed runs (gate 6) on a quiet machine.

**The remedy of D187, on paper (2026-12-03; not built, not measured; version 3 after a review and a re-check the same day).** `docs/DESIGN-PIECES.md`, gate 4, "Gate 4b", and D188 to D194 (PROPOSED). A FLAT level of a span filter (a text of one word or a phrase, a KEY: a term condition of the same level such as a trace id, a session or a user, and at most a time range) takes, in a segment where the shortest key's list has `T` documents or fewer (`doc_freq`, one look in the word list, no probe), the DIRECT PATH: the live documents of that list, the other keys and the range asked at each one, and each candidate's text tested alone (its own word lists; `holds` of D on its recipe, read in packed runs and never expanded, for a phrase with a pointer). It works only through named primitives, each charged in STEPS before it runs by data known before (the length of a list, the blocks of its positions, the count of a column's values); a FUEL of `F` steps for the whole call bounds all of it, and when it cannot pay, today's whole answer answers and nothing of the direct work is kept. One `Ask` for each call holds the fuel and two budgets (16 MiB for the whole path of the call, a smaller one for the direct path). `contains`, `prefix`, `errorText`, a time range alone, a level with `and`, `or` or `not`, and trace queries with a summary filter keep today's path (the trace id pushed into the span joins is 4c, D194, on paper). The fixed cost of a query is cut only where a profile shows it. Targets and stop rule (D193): a phrase next to a trace id at most 1.5 times pieces off; one word with a trace id, the kinds with a session or a user, the kinds with no filter and the hour kind at most 3 times; `contains` of several words (gate 5) and a long phrase over a cut on the full history (profiled first, remedy on paper before gate 5) are not in it.

**The review of version 1** (Codex Astra, 2026-12-03, read only: the design at `58396b1`, the code of gate 4, `main` at `1cd0e09`; "build it after changes"; its report is not in the repo). Six changes, each answered in version 2 (the table at the start of "Gate 4b" says where): (1) a `contains` tested in the small index of one candidate would answer where today's path gives the error of the limit of expansions on the original segment: only one word and a phrase take the direct path; (2) a probe of `T + 1` documents is no cheap bound: replaced by `doc_freq` of a mandatory key; (3) the work limit's bound "about two times the whole answer" did not hold: withdrawn, replaced by an added fuel with three outcomes kept apart; (4) the 16 MiB was per text part, and temporaries were not reserved: one `Ask` for a call; (5) a span filter is not a trace query: the scope is a table; (6) an explicit acceptance and a matrix of proof: ten promises, tests T1 to T20, planted bugs N1 to N23 run with the fallback off. Its smaller path (a term's list as the source of the candidates) is taken; its other idea (the public `get_trace`) is not: it builds every span and every history of a trace, with no bound.

**The re-check of version 2** (Codex Astra, 2026-12-03, read only, at `9f9195c`; "build it after changes"). Checked clean: the rule of the keys (every old answer is in the live list of each mandatory key: the same `Term` as today's `TermQuery`), two copies of one span id, the commit that a search reads, the errors of patterns, the split of summaries and spans, the owner of the budget. Two P1 changes, answered in version 3: (1) the fuel did not bound the work: one seek of Tantivy walks a skip list (`skip.rs`), a `RangeQuery` scorer scans its column when it is made (`RangeDocSet::new`), an exclusion walks when it is made, and the fallback does the work again: version 3 charges each named primitive its work in steps before it runs, makes no scorer of a condition, keeps levels with `and`, `or` or `not` on today's path, and states the worst case exactly (the whole path of the call + at most `F` steps + a fixed bookkeeping); test T21 replays each primitive's work and must fail first on the charge of version 2; (2) a recipe is stored in packed runs of up to 256 pieces, and gate 4 expands it with no reservation (`long` and B): version 3 never expands it. Wall time stays a measured target.

**A limit of gate 4 that the review found** (read in the code, not run). The search budget of 16 MiB (6.7 point 3, D183) is counted for each text PART (`FastWeight::search_lease` charges `Part.cells.bytes`; `Store::build` makes one `Part` for each part, and each word of `Words` is a part), not for each search: a query of several parts can hold several times 16 MiB. The 64 MiB of the store still bound the total of the CHARGED reader state (not the memory of the process), so no answer changes; another search may then fall back to the scan sooner. And `long` copies the places of the anchor (`places.clone()`) and the matcher of the cells grows its positions with no reservation: small temporaries that the budget does not see. Gate 4b fixes both (D191; tests T14, T15). *Corrected 2026-12-03 (review B, finding 1):* gate 4b fixed the copy and the budget for each part; the matcher's positions and starts stayed unreserved (and so did buffers of the direct path) until the fix of B1 (`tests/budget.rs`, F77 "The fixes of the two reviews").

**To merge with `main` before gate 4b is built** (this branch starts at `b22bf10`; `main` is at `1cd0e09`). (1) The faster plan of the writer (F69, D170 to D173: `plan::BatchWords`, `Writer::batch_words`): no line of the fast search changes, but four planted edits of `results/anu72-step3/plant-gate4.py` (E21 to E24) find their code twice in `plan.rs` now (the plan and its test reference `plan_reference`): narrow them to the product's `plan`, and plant every bug of gate 4 again on the merged code. (2) D171: under a collision of identities over two batches, W and the stitches follow the first incoming text: the fast search must not take I2 and I3 as true there; check every test that forces a collision over batches and also searches (`an_equal_hash_is_not_an_equal_piece`). (3) Schema 12 (F72, D210 to D212, `SCHEMA_VERSION` 12): no fieldnorms; `started_at` and four other fields are columns with no terms. The fast search reads `started_at` only as a column and runs with scoring off: no change expected; to prove with the suites. (4) Files both sides changed: `docs/PLAN.md` and `docs/FINDINGS.md` (rows and sections appended after D167 and F68: keep both, in number order: F69, F70, F71, F72), `docs/DESIGN-PIECES.md` and `docs/PRODUCT.md` (the status of ANU-72), `crates/core/docs/agent-pieces.md`, `agent-queries.md`, `crates/core/AGENTS.md`, `docs/agents/lessons.md`, `results/planted-bugs-anu72-step3.jsonl` (both appended: keep both blocks), `crates/core/tests/pieces.rs` (main added tests; this branch changed two counts of the scan). (5) After the merge: every suite, the model test, and the measure of F70 again on stores of schema 12 with the faster writer (the numbers above are of schema 11 and the writer of 3b-2).


**Again on schema 12, after the merge with `main` (2026-12-03; `results/anu72-step3/search-gate4-s12-<set>.json`; the same harness and binary of gate 4 built from `8e296df`; rough clocks of a busy machine).** The seven data sets loaded again with the faster writer (D170) and schema 12: 1,022 queries, **0 answers differ**. The directions are those of the table above: a phrase of 2 to 6 words next to a trace id 2.79 (`real-lmcache-new`), 8.74 (`real-wildchat`), 17.08 (`real-swe-smith`), 3.57 (`small`), 1.30 (`real-lmcache`), 1.58 (`heavy`) times pieces off on the count; the stop rule of gate 4 stays hit (D187). Gate 4b (F77) is the attempt at its remedy.
## F71. Disk on text with few repeats: where Quickwit's 10% comes from, and what each idea saves (bytes only)

**Status: MEASURED for bytes. No times** (two other builders ran on this machine: every time in these files is from a busy machine and is not a result; a quiet run times what is chosen). Date: 2026-12-03. Ticket ANU-72. Base: `main` at `b22bf10`, plus measurement tools only (`disk::docs`, `disk::rival` in `crates/core/src/disk.rs`; commits `4171022`, `b107faa`). No default changed and no decision taken. Results: `results/disk-nonrepeat/` (table script `table.py` -> `TABLES.md`, `summary.json`; run scripts `scripts/*.sh`; scratch switches `experiment.patch`, `experiment-sstable.patch`). One machine (macOS, Apple silicon, AC power). Read with the research report of the same day (`/tmp/magpie-disk-nonrepeating-brainstorm.md`, not in the repo).

**In plain words.** With pieces on, Magpie is up to 81% smaller where agent traces repeat their history, but on text with few repeats pieces save almost nothing (`small` 0.65%, `real-wildchat` 1.55%, F68). On `small`, Quickwit was 10.3% smaller and OpenObserve 5.2% smaller than Magpie (old runs). Quickwit uses the same search engine, so we built Quickwit's own field list in our engine on the same data and compared part by part. That copy is not Quickwit, so what follows is an inference from a measured copy: it supports the view that what Magpie keeps (its schema, its features, its layout) explains much of the gap on `small`; the exact split of the gap between the two engines is not measured. The five parts we can name, each measured alone in Magpie (they share some bytes and do not add up to the gap): a second index that Magpie keeps for its trace lists (6.9% of the store on `small`, 9.4% on `real-wildchat`), the form of the word lists (4.7% and 6.3%), number fields that are indexed but only ever read from their columns, with scoring data for numbers that nothing scores (together 3.3% and 1.75%), and an index kept in several parts on disk in place of one (1.9% and 3.3%). Then we measured every idea alone, and the lossless ones together in one real run.

### 1. Baselines (fresh loads, the default doc store zstd 9 in 1 MiB blocks)

| data set | raw bytes | pieces | store bytes | store / raw | span doc store | traces index | segments (spans, traces) |
|---|---:|---|---:|---:|---:|---:|---|
| small | 1,132,541,551 | on | 532,060,654 | 0.4698 | 166,012,986 | 36,868,322 | 3, 3 |
| small | | off | 535,530,656 | 0.4729 | 166,057,563 | 36,867,288 | 3, 3 |
| real-wildchat | 899,301,207 | on | 589,250,831 | 0.6552 | 196,214,200 | 55,465,875 | 7, 6 |
| real-wildchat | | off | 598,508,569 | 0.6655 | 195,245,246 | 55,448,393 | 7, 6 |

These are F68's sizes within 0.003% (`parts-base-*.json` against `results/anu72-step3/disk-parts-3b2-*.json`). The scratch build with no switch on gives the same bytes within 0.004% (`parts-scratch-*.json`): the switches change nothing when they are off. Rivals on `small` (old runs, `results/*-small.json`): Quickwit 0.9.3 477,106,176 (0.4213 of raw; the gap to Magpie with pieces on is 54,954,478 bytes, 10.33% of the store), OpenObserve 1.2.0 504,635,392 (gap 27,425,262, 5.15%), ClickHouse 26.10 with a text index 735,673,247 (Magpie is smaller). No rival was run on `real-wildchat`.

### 2. Why Quickwit is smaller with the same engine

**What was measured, and what is inferred.** Quickwit was not run (it needs Docker). `disk::rival` puts the spans of a data set into one Tantivy 0.27 index with the doc mapping of our Quickwit harness (`bench/quickwit/index.yaml`) and the settings read in Quickwit's public source at v0.9.3: the `default` tokenizer is SimpleTokenizer + RemoveLongFilter(255) + LowerCaser; text is stored, `record: basic` unless set, no fieldnorms; numbers and dates `set_indexed()` (no fieldnorms); `_field_presence` is `INDEXED` (with fieldnorms) and holds one term for each field that is indexed and not fast; doc store zstd 8 in blocks of 1,000,000 bytes; one segment (Quickwit's run on `small` had one split). Quickwit builds Tantivy with its `quickwit` feature, which makes the word lists sstable: `results/disk-nonrepeat/sstable-rival` is the same code built with that feature. **The emulation with sstable is 470,745,646 bytes on `small`, 6,360,530 bytes (1.33%) under Quickwit's old measured 477,106,176.** The two numbers are not counted the same way: the emulation is the file lengths of Tantivy 0.27 (release `=0.27.0` with the `quickwit` feature); Quickwit's is `du` of its index folder (blocks of the file system, the metastore, a split footer and a hot cache), built by its own Tantivy (git rev `71484e2`, `quickwit/Cargo.toml` at v0.9.3), and the emulation puts small ids in `_field_presence` where Quickwit puts hashes of paths. The 6.4 MB between them is not split into those causes, and no part of Quickwit's own files was measured. So the parts below are the parts of the copy, a credible model of Quickwit's number, not a measurement of Quickwit.

By part, MB (10^6 bytes; `rival-quickwit-mapping-*.json`, `parts-base-*.json`):

| part | `small`: Quickwit mapping, FST | sstable | Magpie off: spans | traces | Magpie on: spans | traces |
|---|---:|---:|---:|---:|---:|---:|
| doc store | 168.7 | 168.7 | 166.1 | 20.1 | 166.0 | 20.1 |
| span lists | 170.7 | 170.7 | 171.4 | 1.7 | 179.6 | 1.7 |
| positions | 97.6 | 97.6 | 99.3 | 0.0 | 76.4 | 0.0 |
| word lists | 37.1 | 15.4 | 29.6 | 9.2 | 35.3 | 9.2 |
| columns | 17.6 | 17.6 | 25.0 | 4.9 | 30.4 | 4.9 |
| fieldnorms | 0.8 | 0.8 | 7.3 | 0.9 | 7.3 | 0.9 |
| **total** | **492.4** | **470.7** | **498.6** | **36.9** | **495.1** | **36.9** |

| part | `real-wildchat`: Quickwit mapping, FST | sstable | Magpie off: spans | traces | Magpie on: spans | traces |
|---|---:|---:|---:|---:|---:|---:|
| doc store | 197.7 | 197.7 | 195.2 | 34.1 | 196.2 | 34.1 |
| span lists | 110.3 | 110.3 | 127.7 | 1.7 | 127.6 | 1.7 |
| positions | 114.1 | 114.1 | 155.1 | 0.0 | 133.2 | 0.0 |
| word lists | 146.1 | 57.1 | 46.1 | 12.0 | 54.4 | 12.0 |
| columns | 11.1 | 11.1 | 14.7 | 6.5 | 18.2 | 6.5 |
| fieldnorms | 0.5 | 0.5 | 4.1 | 1.1 | 4.1 | 1.1 |
| **total** | **579.7** | **490.8** | **543.0** | **55.4** | **533.7** | **55.5** |

In the copy the text itself costs the same as in Magpie: the stored spans (166 against 169 MB), the span lists of `input` and `output` (161.8 against 157.5 MB) and their positions (99.2 against 97.6 MB) are within a few percent on `small`, where both tokenizers make the same words (dictionary words, no escapes). **Every structure that Magpie keeps and Quickwit does not**, measured in Magpie, each alone (pieces on, `small` / `real-wildchat`, bytes; rows share bytes):

| structure | what it gives | `small` | `real-wildchat` |
|---|---|---:|---:|
| the traces index (one summary per trace, scores, saved sums, sessions, the commit record) | lists of traces and sessions, trace filters and sums, scores | 36,868,322 (6.93%) | 55,465,875 (9.41%) |
| of it: the previews of the summaries (`tr_input`, `tr_output`, 200 characters each), by a load without them | a list page reads no stored span (F49) | 17,716,024 | 30,759,402 |
| of it: the second word list of the trace id (a summary has it in `trace_id` and in `tr_id`; one of the two, not measured without it) | lookups of summaries and of scores by trace | 3,200,699 | 4,269,144 |
| the stored previews of pointer texts (`pv_in`, `pv_out`), by the same load | a preview never reads an owner | 1,665,444 | 961,559 |
| fieldnorms of the 9 indexed number and bool fields, both indexes (Quickwit: 1 field) | nothing: no query scores | 8,209,719 | 5,197,923 |
| word lists, span lists and fieldnorms of the 5 fields that only a range reads (below; it shares the fieldnorms of 5 fields with the row above: the two rows together are 17,644,806 and 10,296,440 by a load) | nothing: Tantivy answers a range from the column | 14,004,891 by a load | 7,978,384 by a load |
| span columns Quickwit has not: `ended_at`, `duration_ms`, `total_tokens`, `trace_num`, `name`, `has_error`, `is_root` (the empty columns of about 80 other fields add 5,868 and 13,609 bytes: 36 to 356 bytes each) | sort by end or duration, sums of all tokens, the trace number of pieces, group by name | 7,412,797 | 3,784,856 |
| W, stitches, `r_piece`, piece columns (pieces on only; F68) | fast word and phrase search over pointer texts | 53,454,634 | 25,063,974 |
| 3 or 7 segments in place of one (by `merge_one` on a copy) | less merge work while the store is written | 9,824,177 | 19,253,838 |
| word lists as FST in place of sstable (Magpie built both ways) | warm text queries 10 to 20x faster (F15), `contains` and `prefix` | 25,182,799 | 37,261,123 |

What Quickwit keeps and Magpie does not: word and span lists for `endedAt`, `inputTokens`, `outputTokens` and `_field_presence` (with its fieldnorms): 7,697,018 bytes on `small`, 4,745,346 on `real-wildchat` (sstable).

**The tokenizer on `real-wildchat`.** On `small` both tokenizers give the same words. On real chat they do not: Quickwit's `default` makes a run of Chinese or Japanese characters one word (and drops it over 255 bytes), Magpie makes each character a word, Thai and Korean pairs, and indexes a word after a JSON escape twice (`tokenizer.rs`). The same Quickwit mapping with Magpie's analyzer (`DISK_TOKENIZER=magpie`, FST, `rival-quickwit-mapping-magpie-tokenizer-real-wildchat.json`): 532,153,733 bytes against 579,735,117. Magpie's words cost 18.4 MB more span lists and 39.7 MB more positions, and save 105.6 MB of word lists (FST). So part of Quickwit's smaller span and position lists on real chat is search that Quickwit does not do (a word inside a run of Chinese text): it is not a gap to close.

### 3. Experiment A: the doc store

**Levels and blocks** (`disk::recompress` on each store: every stored document through Tantivy's own `StoreWriter` at each setting; `sweep-*.json`). Its try at today's setting was within 0.03% (`small`) and 0.07% (`real-wildchat`) of the span `.store` files; for the summaries the real files are 1.2% and 1.6% larger than their try (many small commits leave short blocks that a merge stacks and never packs again). Whole store = today's store + the try's span doc store - the try at today's setting. The traces index stays at zstd 3 in 16 KiB blocks (`TRACES_DOC_STORE`). Pieces on:

| zstd | block | `small`: span doc store | whole store | saved | % | `real-wildchat`: span doc store | whole store | saved | % |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 8 | 1,000,000 | 166,526,292 | 532,614,060 | -553,406 | -0.10% | 196,902,409 | 590,062,232 | -811,401 | -0.14% |
| 9 | 1,048,576 | 165,972,886 | 532,060,654 | 0 | 0.00% | 196,091,008 | 589,250,831 | 0 | 0.00% |
| 12 | 1,048,576 | 164,499,386 | 530,587,154 | 1,473,500 | 0.28% | 195,248,673 | 588,408,496 | 842,335 | 0.14% |
| 15 | 1,048,576 | 163,547,521 | 529,635,289 | 2,425,365 | 0.46% | 193,386,662 | 586,546,485 | 2,704,346 | 0.46% |
| 19 | 1,048,576 | 157,010,546 | 523,098,314 | 8,962,340 | 1.68% | 180,789,011 | 573,948,834 | 15,301,997 | 2.60% |
| 22 | 1,048,576 | 156,931,584 | 523,019,352 | 9,041,302 | 1.70% | 180,739,558 | 573,899,381 | 15,351,450 | 2.61% |
| 9 | 2,097,152 | 160,500,271 | 526,588,039 | 5,472,615 | 1.03% | 188,949,246 | 582,109,069 | 7,141,762 | 1.21% |
| 12 | 2,097,152 | 158,346,015 | 524,433,783 | 7,626,871 | 1.43% | 187,556,498 | 580,716,321 | 8,534,510 | 1.45% |
| 15 | 2,097,152 | 157,071,006 | 523,158,774 | 8,901,880 | 1.67% | 185,151,586 | 578,311,409 | 10,939,422 | 1.86% |
| 19 | 2,097,152 | 149,549,438 | 515,637,206 | 16,423,448 | 3.09% | 173,047,548 | 566,207,371 | 23,043,460 | 3.91% |
| 22 | 2,097,152 | 149,471,980 | 515,559,748 | 16,500,906 | 3.10% | 172,995,329 | 566,155,152 | 23,095,679 | 3.92% |
| 9 | 4,194,304 | 156,065,404 | 522,153,172 | 9,907,482 | 1.86% | 183,599,837 | 576,759,660 | 12,491,171 | 2.12% |
| 12 | 4,194,304 | 153,047,284 | 519,135,052 | 12,925,602 | 2.43% | 181,405,907 | 574,565,730 | 14,685,101 | 2.49% |
| 15 | 4,194,304 | 151,399,000 | 517,486,768 | 14,573,886 | 2.74% | 178,341,768 | 571,501,591 | 17,749,240 | 3.01% |
| 19 | 4,194,304 | 142,835,778 | 508,923,546 | 23,137,108 | 4.35% | 166,500,722 | 559,660,545 | 29,590,286 | 5.02% |
| 22 | 4,194,304 | 142,761,721 | 508,849,489 | 23,211,165 | 4.36% | 166,444,265 | 559,604,088 | 29,646,743 | 5.03% |

The summary blocks (16 KiB, the traces doc store, pieces on; the control try is at level 3):

| zstd | `small` traces doc store | `real-wildchat` traces doc store |
|---:|---:|---:|
| 3 | 19,906,339 | 33,614,189 |
| 9 | 19,357,724 | 32,221,323 |
| 19 | 19,090,985 | 30,633,830 |

The level alone (same 1 MiB blocks, so a read unpacks the same bytes as today) saves 8,962,340 bytes (1.68%) on `small` and 15,301,997 (2.60%) on `real-wildchat` at level 19; level 22 adds almost nothing. Larger blocks save more, and each read of one span or a page row unpacks 2 or 4 times more (F50 measured the 1 MiB cost: one trace 0.3 to 0.5 ms, a page of 50 rows with previews 2.9 to 6.2 ms). The summary blocks at level 19 (16 KiB, as today) save 815,354 bytes on `small` and 2,980,359 on `real-wildchat`.

**A trained zstd dictionary, offline** (`dict.py`, `dict-*.json`; python-zstandard 0.23 with zstd 1.5.6). `disk::docs` writes each stored document with its trace number and hour. About 1 in 10 trace-hours trains the dictionary (a hash of the trace number and hour); the other trace-hours are the test, so train and test share no trace-hour. The test documents are put into blocks by Tantivy 0.27's rule, segment by segment, and each block is packed with and without the dictionary. The net saving counts the dictionary once. Pieces on (with pieces off a dictionary saves 0.5 to 1.6 points more of the span blocks, and the same of the summaries within 0.2 points: `dict-*-off.json`):

| index | zstd | block | dictionary | `small`: plain (test) | with | net % of plain | store saving | `real-wildchat`: plain (test) | with | net % of plain | store saving |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| spans | 9 | 1,048,576 | 16,384 | 148,909,035 | 158,722,956 | -6.60% | -10,957,549 | 177,700,076 | 187,132,881 | -5.32% | -10,431,969 |
| spans | 9 | 1,048,576 | 65,536 | 148,909,035 | 153,261,175 | -2.97% | -4,917,570 | 177,700,076 | 179,074,400 | -0.81% | -1,583,047 |
| spans | 9 | 1,048,576 | 112,640 | 148,909,035 | 152,527,908 | -2.51% | -4,147,183 | 177,700,076 | 178,562,684 | -0.55% | -1,065,121 |
| spans | 9 | 1,048,576 | 262,144 | 148,909,035 | 137,357,534 | 7.58% | 12,616,183 | 177,700,076 | 169,034,695 | 4.73% | 9,306,061 |
| spans | 9 | 1,048,576 | 1,048,576 | 148,909,035 | 131,026,226 | 11.31% | 18,888,284 | 177,700,076 | 163,165,949 | 7.59% | 14,999,825 |
| spans | 9 | 65,536 | 112,640 | 179,051,781 | 151,106,355 | 15.54% |  | 210,458,139 | 187,641,260 | 10.79% |  |
| spans | 9 | 16,384 | 112,640 | 215,617,319 | 167,068,612 | 22.46% |  | 233,416,149 | 197,536,479 | 15.32% |  |
| traces | 3 | 16,384 | 16,384 | 17,861,245 | 16,591,636 | 7.02% | 1,415,183 | 30,170,576 | 27,442,739 | 8.99% | 3,070,656 |
| traces | 3 | 16,384 | 65,536 | 17,861,245 | 15,829,452 | 11.01% | 2,225,444 | 30,170,576 | 25,511,402 | 15.23% | 5,207,161 |
| traces | 3 | 16,384 | 112,640 | 17,861,245 | 15,547,083 | 12.33% | 2,496,729 | 30,170,576 | 24,918,560 | 17.03% | 5,830,965 |
| traces | 3 | 16,384 | 262,144 | 17,861,245 | 14,872,834 | 15.26% | 3,107,485 | 30,170,576 | 23,797,608 | 20.25% | 6,950,020 |

"store saving" = (1 - with / plain) x the doc store of the store - the dictionary; given where the arm has today's block size and level.

- **Small dictionaries make 1 MiB blocks larger**: 16 KiB +6.6% on `small`, +5.3% on `real-wildchat`. The zstd CLI 1.5.7 does the same on the same blocks with the same dictionary (`dict-probe-small-on.json`: +6.6% with both). A dictionary pays on 1 MiB blocks from 256 KiB up; 1 MiB is the best size tried.
- On real chat a dictionary saves less than on the made-up text of `small` (7.6% against 11.3% of the span blocks), and more on summaries (20.3% against 15.3%): the summaries are short previews in small blocks.
- On top of level 19: at level 19 the same 1 MiB dictionary still makes the span blocks 16.3% smaller on `small` (140,869,357 -> 117,949,570 on the test) and 9.2% on `real-wildchat` (163,169,208 -> 148,097,974), GROSS; net of the dictionary (1,048,576 bytes) 15.53% and 8.59%: the dictionary and the level add up (`dict-level19-*.json`; the level-9 arm of that run is within 0.05% of the first run: the samples of the training differ).
- A dictionary can buy speed in place of bytes: 64 KiB blocks with a 110 KiB dictionary are 151.1 MB on the test of `small`, against 148.9 MB for 1 MiB blocks with none, and a read unpacks 16 times fewer bytes (`real-wildchat`: 187.6 against 177.7 MB).
- Tantivy 0.27's `Compressor` has no dictionary: a dictionary needs a codec of our own in the doc store (or a change of Tantivy), a dictionary kept with each generation of files, masked and purged with the store (it holds text).

### 4. Part 3: what a feature costs, by a real load with a switch

A scratch build of `experiment.patch` (never the product): `MAGPIE_EXP_NO_NORMS=1` indexes the 9 number and bool fields without fieldnorms; `MAGPIE_EXP_RANGE_COLUMNS=1` makes `started_at`, `tr_started_at`, `ss_started_at`, `ru_hour` and `sc_value` columns (and stored) only; `MAGPIE_EXP_NO_PREVIEWS=1` stores no preview (`pv_*`, `tr_input`, `tr_output`). `experiment-sstable.patch` builds the whole workspace with Tantivy's `quickwit` feature. Each against the scratch build with no switch (sstable: against the base load), with `disk::parts` after the load:

| switch | pieces | `small` saved | % | `real-wildchat` saved | % | parts that moved |
|---|---|---:|---:|---:|---:|---|
| `MAGPIE_EXP_NO_NORMS=1` | on | 8,211,297 | 1.54% | 5,198,246 | 0.88% | spans.fieldnorms, traces.fieldnorms |
| `MAGPIE_EXP_NO_NORMS=1` | off | 8,215,974 | 1.53% | 5,191,164 | 0.87% | spans.fieldnorms, traces.fieldnorms |
| `MAGPIE_EXP_RANGE_COLUMNS=1` | on | 14,004,891 | 2.63% | 7,978,384 | 1.35% | spans.fieldnorms, spans.span_lists, spans.word_lists, traces.fieldnorms, traces.span_lists, traces.word_lists |
| `MAGPIE_EXP_RANGE_COLUMNS=1` | off | 13,999,278 | 2.61% | 7,991,984 | 1.34% | spans.fieldnorms, spans.span_lists, spans.word_lists, traces.fieldnorms, traces.span_lists, traces.word_lists |
| both | on | 17,644,806 | 3.32% | 10,296,440 | 1.75% | spans.fieldnorms, spans.span_lists, spans.word_lists, traces.fieldnorms, traces.span_lists, traces.word_lists |
| both | off | 17,644,222 | 3.29% | 10,304,334 | 1.72% | spans.fieldnorms, spans.span_lists, spans.word_lists, traces.fieldnorms, traces.span_lists, traces.word_lists |
| sstable word lists | on | 25,182,799 | 4.73% | 37,261,123 | 6.32% | spans.word_lists, traces.word_lists |
| sstable word lists | off | 21,562,834 | 4.03% | 32,087,682 | 5.36% | spans.word_lists, traces.word_lists |
| `MAGPIE_EXP_NO_PREVIEWS=1` | on | 19,381,649 | 3.64% | 31,720,164 | 5.38% | spans.doc_store, traces.doc_store |
| `MAGPIE_EXP_NO_PREVIEWS=1` | off | 17,715,024 | 3.31% | 30,765,932 | 5.14% | traces.doc_store |

**Answers.** With pieces off, every checked answer is right; each query once, times not used (`query-checks.json`: the query id, ok, status and counts of each run, no text). No norms: Q1 to Q8 only, on both data sets. Range columns, both, and sstable: Q1 to Q8 on both data sets, and on `small` also Q12 to Q23 after the extra load (scores, sessions, sums by hour, time ranges), 22 checks. The combined run: Q1 to Q8 on both, before its merge. The previews switch changes answers on purpose (no preview): its bytes are the price of the feature, not an option.

**Why the range columns are safe to try.** Tantivy 0.27 `RangeQuery::weight` (`query/range_query/range_query.rs`) uses the column (`FastFieldRangeWeight`) for any fast field of a number type, and every query of these five fields in the engine is a `RangeQuery` (`query.rs` `time_range`, the saved sums `ru_hour`, scores `sc_value`, the deletes of `retain` and of a rebuild): their word lists and span lists are written and never read. The query path is the same code with or without `INDEXED`. Not timed: one busy-machine load of `small` with the switch took 264 s against 79 s for the control just before it; the sweep, the dictionary test and other helpers' runs shared the machine, so that number says nothing, and the quiet run must time the load and the time-range queries.

### 5. Each idea alone, and the lossless ones together

Against the store with pieces on (`summary.json` `ideas`). The two dictionary rows are ESTIMATES: the offline ratio of the held-out blocks times the doc store of the real store, minus one dictionary; no store with a dictionary was built. Gap columns: the bytes still to save after the idea alone; a negative gap means smaller than the rival. On `real-wildchat` the only reference is the EMULATED Quickwit mapping with sstable (490,762,969; not Quickwit, and it does not search Chinese words inside a run).

| idea | small saved | % | real-wildchat saved | % | small: gap to Quickwit after | small: gap to OpenObserve after | wildchat: gap to the emulated Quickwit after | source |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| zstd 19, span blocks 1 MiB (as today) | 8,962,340 | 1.68% | 15,301,997 | 2.60% | 45,992,138 | 18,462,922 | 83,185,865 | sweep |
| zstd 22, span blocks 1 MiB | 9,041,302 | 1.70% | 15,351,450 | 2.61% | 45,913,176 | 18,383,960 | 83,136,412 | sweep |
| zstd 19, span blocks 4 MiB | 23,137,108 | 4.35% | 29,590,286 | 5.02% | 31,817,370 | 4,288,154 | 68,897,576 | sweep |
| ESTIMATE: zstd dictionary on span blocks (level 9, 1 MiB; best size; offline ratio x the real doc store, net of the dictionary) | 18,888,284 | 3.55% | 14,999,825 | 2.55% | 36,066,194 | 8,536,978 | 83,488,037 | dict, estimate |
| summary blocks zstd 19 (16 KiB as today) | 815,354 | 0.15% | 2,980,359 | 0.51% | 54,139,124 | 26,609,908 | 95,507,503 | sweep |
| ESTIMATE: zstd dictionary on summary blocks (level 3, 16 KiB; best size; offline ratio x the real doc store, net) | 3,107,485 | 0.58% | 6,950,020 | 1.18% | 51,846,993 | 24,317,777 | 91,537,842 | dict, estimate |
| no fieldnorms on the 9 number fields | 8,211,297 | 1.54% | 5,198,246 | 0.88% | 46,743,181 | 19,213,965 | 93,289,616 | load |
| range-only fields as columns, not indexed (5 fields) | 14,004,891 | 2.63% | 7,978,384 | 1.35% | 40,949,587 | 13,420,371 | 90,509,478 | load |
| the two above together | 17,644,806 | 3.32% | 10,296,440 | 1.75% | 37,309,672 | 9,780,456 | 88,191,422 | load |
| one segment per index | 9,824,177 | 1.85% | 19,253,838 | 3.27% | 45,130,301 | 17,601,085 | 79,234,024 | merge |
| word lists as sstable (Tantivy feature `quickwit`) | 25,182,799 | 4.73% | 37,261,123 | 6.32% | 29,771,679 | 2,242,463 | 61,226,739 | load |
| COMBINED, one real run: no norms + range columns + zstd 19 / 1 MiB + one segment | 36,409,462 | 6.84% | 45,112,615 | 7.66% | 18,545,016 | -8,984,200 | 53,375,247 | load+merge |
| (a cost, not an option) no previews: tr_input/tr_output + pv_in/pv_out | 19,381,649 | 3.64% | 31,720,164 | 5.38% | 35,572,829 | 8,043,613 | 66,767,698 | load |
| (a ceiling, not an option) W: all its bytes (F68) | 35,104,850 | 6.60% | 18,933,750 | 3.21% | 19,849,628 | -7,679,588 | 79,554,112 | parts |

The ideas share bytes: the level, the dictionary and the previews all act on the doc stores, and sstable and one segment both act on the word lists. Only the COMBINED row is a sum that was measured as one store: `small` with pieces on: 495,651,192 bytes (0.4376 of raw), 36,409,462 (6.84%) less than today: **8,984,200 bytes under OpenObserve's old run, 18,545,016 bytes over Quickwit's**. `real-wildchat`: 544,138,216 bytes (0.6051 of raw), 45,112,615 (7.66%) less; 53,375,247 over the emulated Quickwit mapping. With pieces off: `small` 500,830,134 (-6.48%), `real-wildchat` 556,293,956 (-7.05%). Q1 to Q8 right on both with pieces off (`combo.sh`). The sum of the three parts measured alone was 36,431,323 on `small` and 44,852,275 on `real-wildchat`: these three do add up.

### 6. What it says

1. **On `small`, a copy of Quickwit's mapping says the gap is mostly what Magpie keeps beside the text, not the text (an inference from a measured copy).** Quickwit's field list in our Tantivy, with sstable word lists as Quickwit has them, is 470.7 MB, 1.33% under Quickwit's old 477.1 MB; the two are counted in other ways (file lengths against `du`) and built by other Tantivy revisions, and the 6.4 MB between them is not explained part by part. In the copy, the stored spans, the span lists and the positions of the text cost the same as in Magpie (within 3%). What Magpie keeps beside the text, each measured alone in Magpie (they share bytes; do not add them): the traces index (36.9 MB, of it 17.7 MB previews), FST in place of sstable word lists (25.2 MB), fieldnorms and the never-read indexes of five number fields (17.6 MB together), three segments in place of one (9.8 MB) and seven more span columns (7.4 MB). Quickwit pays 7.7 MB for indexes Magpie does not keep.
2. **17.6 MB of `small` (3.3%) and 10.3 MB of `real-wildchat` (1.75%) are bytes no query reads**: fieldnorms (nothing scores) and the word and span lists of five fields that only a range reads (Tantivy answers a range from the column). Every checked answer is the same without them. This is the cleanest saving found: it changes no query code path.
3. **The level is worth more than F46 showed, the block size still more.** At today's 1 MiB blocks, zstd 19 packs the span blocks 5.4% (`small`) and 7.8% (`real-wildchat`) smaller than zstd 9; level 22 adds at most 0.05% of them. Level 15 gives only a fifth to a quarter of that: the gain is in zstd's strongest levels (16 and up). 4 MiB blocks at level 19 save 4.4% and 5.0% of the store, with 4 times the bytes to unpack per read.
4. **The lossless set, level 19 and one segment, measured as one store: `small` 495.7 MB (0.4376 of raw), under OpenObserve's old 504.6 MB, 18.5 MB over Quickwit's 477.1 MB.** `real-wildchat` 544.1 MB (-7.7%).
5. **A dictionary is the next big lever, and it adds to level 19**: 1 MiB dictionaries make the span blocks 16.3% (`small`) and 9.2% (`real-wildchat`) smaller than level 19 alone, gross, and 15.53% and 8.59% net of the dictionary (offline, on held-out trace-hours); 15% and 20% net of the summary blocks; a small dictionary makes big blocks worse. It needs a codec of our own (Tantivy 0.27 has none). Estimate, not one store: the combined store of 4 with both dictionaries would be about 468.1 MB on `small`, 9.0 MB under Quickwit (the real run of 4 minus the two offline savings: 24,506,746 and 3,068,198 bytes); on `real-wildchat` about 521.6 MB.
6. **sstable word lists are the largest single saving (4.7%, 6.3%), and the one we already know the price of**: warm text queries 10 to 20 times slower (F15). Most of the word-list bytes on `small` are ids (`span_id` 14.5 MB of 35.3 MB in the span index), not text.
7. **Previews are the price of a fast list page**: 3.6% of `small` and 5.4% of `real-wildchat`. A summary dictionary takes back 3.1 and 7.0 MB of it.
8. **On real chat the emulated Quickwit store is 16.7% smaller than Magpie, and part of that is search Quickwit does not do.** Magpie's tokenizer finds a Chinese word inside a run of characters; it costs 58.1 MB of span lists and positions on `real-wildchat` and saves 105.6 MB of FST word lists against Quickwit's tokenizer. After the combined run and the dictionaries, the estimate is still about 31 MB over the emulated Quickwit: the rest is the traces index (55.5 MB with 30.8 MB of previews) and the word-list form.

### 7. Recommendation (no decision taken here)

In this order; each step is its own change with a test that fails without it, and none changes a default before the quiet timed run.

1. **Schema 12, the lossless trims: -17.6 MB on `small` (3.3%), -10.3 MB on `real-wildchat` (1.75%).** `started_at`, `tr_started_at`, `ss_started_at`, `ru_hour` and `sc_value` become columns (and stored) without `INDEXED`; `doc_type`, `is_root`, `has_error` and `tr_has_error` stay indexed without fieldnorms (`NumericOptions::set_indexed()`). The query code does not change: Tantivy already answers every one of these ranges from the column. To do with it: `SCHEMA_VERSION` 12 and a plan for stores of schema 11 (`open` refuses another schema today: accept both, or keep 11 until a store is written again); the quiet run of the load and of the queries with a time range (Q19 and the others of `bench/SPEC.md` that have one) and the retention delete, which should not move. Lowest risk, first.
2. **zstd 19 for the span blocks at 1 MiB: -9.0 MB (1.7%) and -15.3 MB (2.6%).** A read unpacks the same bytes. The risk is the load: zstd 19 packs much slower than 9 (the gate of the research report: load at most 1.10 times). If it is too slow, pack at 9 when a commit writes and at 19 when a merge writes the segment again (Tantivy stacks blocks at a merge: that needs our own step).
3. **Fewer, larger segments for hours that are done: up to -9.8 MB (1.9%) and -19.3 MB (3.3%)** (one segment is the ceiling). Measure what the merge rule of ANU-65 can reach with a larger final size; it writes more.
4. **Then a doc store dictionary (the step that passes Quickwit on `small`, by the estimate): about -24.5 MB on the span blocks after level 19 and -3.1 MB on the summaries on `small` (-15.7 and -6.8 MB on `real-wildchat`).** A codec of our own in the doc store, a dictionary per generation of files that is masked, purged and backed up with the store; train on earlier trace-hours. Build it behind a switch and measure 1+2+3+4 as one store before any claim.
5. **Experiment B (one W for the spans of an hour) after that**: W is 35.1 MB on `small` (6.6%), 18.9 MB on `real-wildchat`; its gate of 50% net is 17.6 and 9.5 MB.
6. **Not now**: sstable (-4.7%, -6.3%) until a choice per field exists (sstable for ids, FST for text): Tantivy 0.27 has none. An audit item: most `span_id` lookups in the code read here go with a trace id (`export.rs`, `store.rs`), and `score_agg.rs` looks up root span ids as a set; if every use can find the trace first, a lookup by the column inside the trace would drop the 14.5 MB `span_id` word list on `small`. The same for the summary's second word list of the trace id (3.2 MB). Keep the previews.

With 1 to 3 Magpie is measured under OpenObserve's old `small` run; with 4 it is estimated under Quickwit's. Both rivals were run long ago on `small` only: before a claim, run them again on the same data with the same disk count (`bench/run-fair.sh`, Docker), and run one rival on `real-wildchat`.

**Limits.** One machine, busy: no time here is a result, and the costs in time of every idea are OPEN until the quiet run. Two data sets with few repeats (one made up, one real chat); no attribute-heavy OpenTelemetry data. The rivals are old runs on `small` only, with their own disk counts (Quickwit `du`, OpenObserve blocks, Magpie file lengths). The Quickwit emulation is Tantivy 0.27 with Quickwit's settings, not Quickwit 0.9.3 (its own Tantivy fork), and is 1.3% under the measured Quickwit on `small`. The sweep packs the stored documents again into a counter (`disk::recompress`): a real load with blocks over 1 MiB keeps the stacked ends of merged segments and can be a little larger. The dictionary is offline, with python-zstandard (zstd 1.5.6), not the store's zstd 1.6.0 (zstd-sys 2.2.0); on 30 blocks the CLI 1.5.7 gave the same direction with up to 2% other bytes. One segment is `merge_one` (no size limit), not a merge rule a live store can keep. The first copy of Quickwit's mapping used two writer threads and is wrong (`first-try/`, docs/agents/lessons.md).

## F72. Schema 12: no fieldnorms, and the five fields that only a range reads are columns with no terms. The store is 3.3% smaller on `small` and 1.7% on `real-wildchat`; every checked answer is the same

**Status: BUILT, and MEASURED for bytes. No times** (two other builders ran on this machine: no time of these runs is a result; the quiet run times the two options of section 5). Date: 2026-12-03. Ticket ANU-72. Base: `main` at `24866a4`. Commits `534796b` (schema 12), `be3c261` (the bench variant `-one`). Decisions D210 to D212. Results: `results/schema12/` (`run.sh` the loads, `parts-*.json` the bytes, `table.py` -> `TABLES.md` and `summary.json`, `ledger.py` -> `query-checks.json`: query id, ok, status, counts; no text, no times). One machine (macOS, Apple silicon, AC power).

**In plain words.** The store kept two things that no question reads. (1) A "length" byte for each document in 9 number and yes/no fields: Tantivy keeps it to rank results by relevance, and Magpie never ranks that way. (2) A word index for 5 fields of times and score values: every question asks them as a range ("from .. to"), and Tantivy answers a range from the column, not from the word index. Schema 12 keeps neither. The store of `small` is 17.7 MB (3.3%) smaller and that of `real-wildchat` 10.3 MB (1.7%), with pieces on or off, and all 60 checked answers are the same. These are F71's numbers for the same two trims, about 0.002% (at most 0.0025%). A store of schema 11 does not open (no user has one: Magpie has no release yet).

### 1. What changed, and why no answer can change

| field | index | schema 11 | schema 12 | what reads it (`main` at `24866a4`) |
|---|---|---|---|---|
| `doc_type` | both | `INDEXED` (terms and fieldnorms), column | terms (`set_indexed()`), no fieldnorms, column | term queries (`of_type`, the commit record, the score look-ups) |
| `is_root`, `has_error` | spans | `INDEXED`, column | terms, no fieldnorms, column | term queries (`Store::build`: `root_only`, `has_error`) |
| `tr_has_error` | traces | `INDEXED` | terms, no fieldnorms | a term query (trace filter `has_error`) |
| `started_at` | spans | `INDEXED`, column, stored | column, stored | ranges: `time_range` for a span filter, the rebuild's delete of an hour, the drop (`drop_inner`, `retain`), `rollup::from_spans`; the column for lists, merges, export, sums by time |
| `tr_started_at` | traces | `INDEXED`, column | column | ranges: a trace filter, the drop; the column for the trace list and the merge rule |
| `ss_started_at` | traces | `INDEXED`, column | column | ranges: a session filter, the drop of old session rows; the column for the session list |
| `ru_hour` | traces | `INDEXED`, column | column | ranges: the saved rows of a sum (`rollup_query`), the drop of old rows; the column for sums by hour |
| `sc_value` | traces | `INDEXED`, column, stored | column, stored | a range: `min` and `max` of a score filter (`score_query`); the column for sums of scores |

1. **Fieldnorms are read only to score, and no search scores.** Every search of the store runs with scoring off: `Count`, `DocSetCollector` and the collectors of the crate (`requires_scoring` is false in all 12: `query.rs`, `rollup.rs`, `score_agg.rs`), `EnableScoring::disabled_*` where the code makes a weight by hand (`export.rs`, `query.rs`, `store.rs`, `scan.rs`), and a delete query (Tantivy 0.27 `IndexWriter::delete_query` makes its weight with scoring off). With scoring off Tantivy 0.27 reads no fieldnorm: `TermWeight::fieldnorm_reader` and `PhraseWeight::fieldnorm_reader` give a constant. No code of the workspace reads a fieldnorm: only the test tool `disk.rs` and the bench's own index (`bench/magpie/src/pieces/index.rs`) count their bytes, and the new test looks that there are none. The text fields had no fieldnorms already (`set_fieldnorms(false)`); the `INDEXED` flag on the 9 number and bool fields was the only source.
2. **A range on a fast field is answered from the column.** Tantivy 0.27 `RangeQuery::weight` (`query/range_query/range_query.rs`) gives a `FastFieldRangeWeight` for a fast field of a number type, whatever its index: the five fields were answered from their columns in schema 11 too, by the same code. `sc_at`, the time of a score, was a column with no terms in schema 11 already, and its range filter (`score_query`) always worked.
3. **Nothing else reads the terms of the five.** A search of the workspace for each field (`crates`, `bindings`, `stress`, `bench`) finds ranges, columns, stored values and the writer, and no `TermQuery`, `TermSetQuery` or walk of their word lists. `testing::documents` walks only indexed fields.

### 2. Bytes

Fresh loads with `magpie-bench ingest` (doc store zstd 9 in 1 MiB blocks), `disk::parts` right after the load. Main is F71's base loads (`results/disk-nonrepeat/parts-base-*`, schema 11): `main` at `24866a4` has the same format code (since `b22bf10` only the test tool `disk.rs` changed). "F71 same trims" is F71's scratch load with `MAGPIE_EXP_NO_NORMS=1 MAGPIE_EXP_RANGE_COLUMNS=1` (`parts-lossless-*`), the same two trims as schema 12.

| set | pieces | main | schema 12 | saved | % | F71 same trims | schema 12 minus F71 | % | fieldnorms left | segments (spans, traces) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| small | off | 535,530,656 | 517,876,697 | 17,653,959 | 3.297% | 517,889,396 | -12,699 | -0.002% | 0 | 3, 3 |
| small | on | 532,060,654 | 514,406,550 | 17,654,104 | 3.318% | 514,418,786 | -12,236 | -0.002% | 0 | 3, 3 |
| real-wildchat | off | 598,508,569 | 588,207,703 | 10,300,866 | 1.721% | 588,208,841 | -1,138 | -0.0% | 0 | 7, 6 |
| real-wildchat | on | 589,250,831 | 578,940,988 | 10,309,843 | 1.75% | 578,934,216 | 6,772 | 0.001% | 0 | 7, 6 |

Store against raw: `small` 0.4573 with pieces off (main 0.4729), 0.4542 with pieces on (main 0.4698); `real-wildchat` 0.6541 (0.6655) and 0.6438 (0.6552). No fieldnorm is left in either index of any of the four stores. The parts that moved, `small` (pieces on and off alike): span fieldnorms -7,289,838, span word lists -5,947,801, span lists -2,205,949, traces fieldnorms -919,881, traces word lists -1,034,219; `real-wildchat`: -4,090,005, -2,620,181, -1,045,578, -1,107,918, -1,141,821 (pieces on: -1,141,659). The segments are the same as main's (3 and 3 on `small`, 7 and 6 on `real-wildchat`).

### 3. Answers

- **The four loads**: Q1 to Q8 on both data sets with pieces off and on, and on `small` also the extra load and Q12 to Q23 (scores, sessions, sums by hour, time ranges): 60 checks, all right (`query-checks.json`; each query once, `MAGPIE_BENCH_RUNS=1`).
- **The loads of section 5**: the four loads of `zstd19-b1048576-one`, each checked on the store AFTER its merge into one segment: Q1 to Q8 on both data sets with pieces off and on, and on `small` Q12 to Q23 after the extra load and its merge: 60 checks, all right. (F71 checked its combined store only before the merge.) With the 60 above: 120 checks in 8 runs, all right.
- `bench/magpie/run.sh dev zstd9-b1048576`: 22 checks right; `... dev zstd9-b1048576 live`: 12 checks right (result files in `/tmp`, not results).
- The suites: `cargo test --release -p magpiedb -- --test-threads=4`: 322 passed, 0 failed, 18 ignored; the same with `--features pieces-default`: 322 passed, 0 failed, 18 ignored; `cargo test --release -p magpie-server`: 66 passed, 0 failed, 9 ignored; Node (`npm ci && npm run build && npm test`): 281 passed, 0 failed; Python: 27 tests OK; `cargo check --workspace --all-targets`: clean. (`testdata/query-examples.json` ran in the server, Node and Python.)

### 4. The tests

- `schema12_keeps_no_fieldnorms_and_no_terms_of_range_fields` (`tests/pieces.rs`): a store with spans in six hours, two sessions, an error and scores answers a range on each of the five fields (a span filter, a trace filter, a score filter with `min` and `max`, a session filter, sums by hour before and after a drop), then the test reads the segment files of both indexes: no field has fieldnorms, the five fields are columns with no terms, and each is in use. It FAILED on `main`'s schema (the answers were right; `started_at: a column with no terms`), and it fails with each of two planted half-fixes: `doc_type` with `INDEXED` again (the fieldnorm check), `ru_hour` with terms again.
- `schema11_rejected_per_index_and_open_api` (was `schema10_...`) and `old_scores_stay_valid`: schema 11 is now the version before this build's, refused by a writer, a read-only open and `open_on`, for each index alone and for both. Both FAILED on `main`'s schema (run with `main`'s `span.rs`).

### 5. The two options to time (D212): nothing is a default

(a) **zstd 19 for the span blocks**: the bench variant `zstd19-b1048576`, which the bench parsed already (`doc_store`, `zstd<level>-b<bytes>`): nothing was built. (b) **One segment per index**: F71's one-segment stores were made by `disk::merge_one` after the load (Tantivy's `merge` of every segment, no rule, no size limit), not by a rule that a written store keeps. The bench now has it as the variant suffix `-one` (`merge_to_one`): after each load (`ingest`, `live`, `extra`), under the store's writer lock; its time is `one_segment.merge_seconds` in the result file, not in `ingest_seconds`. The store's merge rule does not change (what leaves several segments after a bulk load is in D212, not measured).

Schema 12 + zstd 19 + one segment (variant `zstd19-b1048576-one`), against F71's combined store (the same three trims plus norms, built by the scratch switches; `parts-combo-one-segment-*`):

| set | pieces | main | schema 12 + zstd 19 + one segment | saved | % | F71 combined | minus F71 | % | segments |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| small | off | 535,530,656 | 500,825,226 | 34,705,430 | 6.481% | 500,830,134 | -4,908 | -0.001% | 1, 1 |
| small | on | 532,060,654 | 495,651,264 | 36,409,390 | 6.843% | 495,651,192 | 72 | 0.0% | 1, 1 |
| real-wildchat | off | 598,508,569 | 556,289,238 | 42,219,331 | 7.054% | 556,293,956 | -4,718 | -0.001% | 1, 1 |
| real-wildchat | on | 589,250,831 | 544,168,557 | 45,082,274 | 7.651% | 544,138,216 | 30,341 | 0.006% | 1, 1 |

On `small` the variant merges twice: after the base load (3 and 3 segments to 1 and 1) and after the extra load (the one segment of the base and the new segments of the extra load, 3 and 3, to 1 and 1): each merge writes the WHOLE store again, also for a small load on top of a big store (`one_segment` in the `extra` step). The merge times of these runs (busy machine) are not results: the quiet run times the load with level 19, the merge, and the queries on one segment (one thread for each query on a store of one segment, F21), and decides the defaults.

### Limits

One machine, busy: no time here is a result. Two data sets with few repeats (`small`, made up; `real-wildchat`, real chat); `heavy`, the `real-swe-smith` and `real-lmcache` sets were not loaded with schema 12 (the trims are per document and per field, so their share there is not known: OPEN). Main's bytes are F71's loads of the same format code, not a new load of `main` (F71's base was within 0.003% of F68's loads of the same code). The answer checks ran each query once. A store of schema 11 is refused, with no migration (D211): the way up is `export` with the old build and `magpie-server import`.

**The timed options of schema 12 (2026-12-03; `results/schema12/timed/`: `plan.txt`, `run.log`, `table.md`, the 27 result files; script `results/schema12/timed-s12.sh`, report `report-s12.py`).** `main` at `1cd0e09` (schema 12), pieces off, the default `zstd9-b1048576` against `zstd19-b1048576` and `zstd19-b1048576-one`, 3 rounds with the order rotated, AC power, no build, test or other agent (`builds=0` on every START line); each load is the full `bench/magpie/run.sh` (every query 8 times, every answer checked); all 27 loads ended with 0 and every answer was right. Ratios to the default of the same round, median over the rounds (span in brackets); "load" includes the `-one` merge.

| Data set | Variant | Store / default | Load / default | Peak / default | Q1 to Q8 median / default |
|---|---|---|---|---|---|
| `small` | zstd 19 | 0.9845 | **5.054** (4.863 to 5.190) | 1.036 | 1.021 |
| `small` | zstd 19, one segment | 0.9671 | **5.341** | 1.032 | 1.019 |
| `heavy` | zstd 19 | 0.9875 | **3.593** | 1.028 | 1.008 |
| `heavy` | zstd 19, one segment | 0.9629 | **3.921** | 1.040 | 0.905 |
| `real-wildchat` | zstd 19 | 0.9743 | **5.044** | 0.941 | 1.067 (0.966 to 1.210) |
| `real-wildchat` | zstd 19, one segment | 0.9457 | **5.502** | 0.930 | **1.234** (1.232 to 1.375) |

**What is decided (D213).** zstd 19 at write time saves 1.3% to 2.6% of the store and makes the load 3.6 to 5 times slower: far over the gate (1.10). **Not a default.** One segment per index (measured here only together with zstd 19) adds a merge of 4.4 s to 14.2 s after a load and made the queries of `real-wildchat` 1.23 times slower: **not a default** either. The bytes of non-repeating text need another way that does not pay at write time: a zstd dictionary at the default level (not measured: F71 measured the dictionary only at level 19), or a higher level only for data that no longer changes (a compaction of old segments, off the write path; not designed). Limits: one machine, one session, 3 rounds; "one segment" alone (with zstd 9) was not timed.

## F73. A zstd dictionary at the default level and below, on the real doc store blocks: offline bytes, and speed as a direction only

**Status: MEASURED offline for bytes** (`results/dict-levels/`). **Speeds are a DIRECTION only**: CPU time on this machine while another builder ran. Date: 2026-12-03. Ticket ANU-72. Base: `main` at `8d535bf` (schema 12), branch `t3/f73-dict-levels`; tools only (`disk::keys` in `crates/core/src/disk.rs`, `dict_levels.py`, `load_probe.py`, `run.sh`, `table.py`). No product change, no decision. One machine (Apple M5, AC power). python-zstandard 0.23.0 (zstd 1.5.6); the store packs with zstd 1.6.0 (zstd-sys 2.2.0).

**Why.** D213 (F72): zstd 19 at write time saves 1.3% to 2.6% and makes the load 3.6 to 5 times slower, so the next disk idea must not pay at write time. F71 measured a dictionary only at level 9 on blocks made again from the documents, and at level 19. This measures it at today's level (9) and below (6, 3), on the blocks the store really wrote.

**How.** `run.sh` loads `small` and `real-wildchat` with pieces on and the default doc store (zstd 9, 1 MiB blocks) on schema 12, runs `disk::parts`, then `disk::keys` (the trace number and hour of every span document; numbers only), then `dict_levels.py`, then deletes the store.
- **The real blocks.** `dict_levels.py` reads each span `.store` file as Tantivy 0.27 writes it: the blocks, the skip index, the doc store footer (u32 version, u64 offset of the skip index, u8 compressor id: 4 is zstd, 15 zero bytes), Tantivy's file footer (JSON, u32 length, u32 1337); a block is a u32 length and one zstd frame. It walks the frames by their block headers and unpacks each one: the blocks as written, also the short ones that a merge stacked. Check: the frames add up to the store's block bytes exactly (`small` 166,007,344; `real-wildchat` 196,209,497), and our zstd level 9 on the test blocks gives the store's own bytes (ratio 1.0000 on `small`, 1.0007 on `real-wildchat`).
- **Train and test share no trace-hour.** Every 10th real block is a train block; the trace-hours of its documents are train keys; every document with a train key is a training sample; a test block is a real block with no document of a train key. `small`: 622 of 860 blocks are test (72%), training from 9,187 of 90,524 trace-hours (90.3 MB); `real-wildchat`: 568 of 726 (78%), 14,989 of 146,177 trace-hours (76.8 MB).
- **Arms.** For each level 3, 6, 9: the test blocks with zstd alone, then with a dictionary of 128 KiB, 256 KiB and 1 MiB trained at that level (samples shuffled with a fixed seed, at most 100 times the dictionary and 64 MB). Every block is unpacked again and compared with the original (no FAIL). The dictionary is counted once. "Implied whole store" = the store - its span doc store + the span doc store x (arm / zstd 9 alone, on the test blocks) + the dictionary: an ESTIMATE from the test blocks, not a store with a dictionary.
- **Speeds.** MB (10^6 bytes) of block payload per CPU second of the compress (or decompress) calls only, summed over 4 threads, with a precomputed dictionary (one per arm, as a codec would keep it). Not a load time.

**`small`, pieces on** (store 514,409,182 bytes, span doc store 166,012,986):

| zstd | dictionary | test bytes | net vs the same level | net vs level 9 (today) | implied whole store | saved | % of store | compress MB/s per CPU s | decompress MB/s per CPU s | training s |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 3 | none | 128,634,397 | 0 (plain) | -7.04% | 526,101,590 | -11,692,408 | -2.27% | 513 | 2188 |  |
| 3 | 131,072 | 132,861,261 | -3.39% | -10.67% | 532,071,975 | -17,662,793 | -3.43% | 516 | 1778 | 3 |
| 3 | 262,144 | 123,089,288 | 4.11% | -2.65% | 518,703,296 | -4,294,114 | -0.83% | 510 | 1893 | 5 |
| 3 | 1,048,576 | 122,147,532 | 4.23% | -2.52% | 518,188,715 | -3,779,533 | -0.73% | 520 | 1775 | 13 |
| 6 | none | 122,599,202 | 0 (plain) | -2.02% | 517,764,110 | -3,354,928 | -0.65% | 214 | 2268 |  |
| 6 | 131,072 | 117,037,454 | 4.43% | 2.50% | 510,211,758 | 4,197,424 | 0.82% | 186 | 1970 | 5 |
| 6 | 262,144 | 114,533,667 | 6.36% | 4.47% | 506,883,907 | 7,525,275 | 1.46% | 185 | 1865 | 10 |
| 6 | 1,048,576 | 112,040,781 | 7.76% | 5.89% | 504,226,476 | 10,182,706 | 1.98% | 170 | 1746 | 26 |
| 9 | none | 120,170,693 | 0 (plain) | 0.00% | 514,409,182 | 0 | 0.00% | 130 | 2251 |  |
| 9 | 131,072 | 117,366,055 | 2.22% | 2.22% | 510,665,713 | 3,743,469 | 0.73% | 86 | 2007 | 10 |
| 9 | 262,144 | 110,915,091 | 7.48% | 7.48% | 501,884,930 | 12,524,252 | 2.43% | 129 | 2098 | 14 |
| 9 | 1,048,576 | 105,771,384 | 11.11% | 11.11% | 495,565,451 | 18,843,731 | 3.66% | 95 | 1713 | 70 |

**`real-wildchat`, pieces on** (store 578,943,295 bytes, span doc store 196,214,200):

| zstd | dictionary | test bytes | net vs the same level | net vs level 9 (today) | implied whole store | saved | % of store | compress MB/s per CPU s | decompress MB/s per CPU s | training s |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 3 | none | 167,504,715 | 0 (plain) | -9.23% | 597,047,351 | -18,104,056 | -3.13% | 451 | 1823 |  |
| 3 | 131,072 | 167,355,882 | 0.01% | -9.22% | 596,987,995 | -18,044,700 | -3.12% | 406 | 1466 | 2 |
| 3 | 262,144 | 163,925,121 | 1.98% | -7.06% | 592,729,491 | -13,786,196 | -2.38% | 375 | 1487 | 4 |
| 3 | 1,048,576 | 163,293,464 | 1.89% | -7.16% | 592,707,733 | -13,764,438 | -2.38% | 401 | 1448 | 12 |
| 6 | none | 155,620,037 | 0 (plain) | -1.48% | 581,841,192 | -2,897,897 | -0.50% | 159 | 1673 |  |
| 6 | 131,072 | 150,726,802 | 3.06% | 1.63% | 575,711,487 | 3,231,808 | 0.56% | 133 | 1431 | 5 |
| 6 | 262,144 | 148,981,201 | 4.10% | 2.68% | 573,609,105 | 5,334,190 | 0.92% | 126 | 1355 | 11 |
| 6 | 1,048,576 | 146,910,556 | 4.92% | 3.52% | 571,746,196 | 7,197,099 | 1.24% | 125 | 1325 | 30 |
| 9 | none | 153,355,128 | 0 (plain) | 0.00% | 578,943,295 | 0 | 0.00% | 94 | 1606 |  |
| 9 | 131,072 | 147,843,216 | 3.51% | 3.51% | 572,022,008 | 6,921,287 | 1.20% | 67 | 1441 | 9 |
| 9 | 262,144 | 145,897,014 | 4.69% | 4.69% | 569,662,961 | 9,280,334 | 1.60% | 86 | 1433 | 16 |
| 9 | 1,048,576 | 141,045,463 | 7.34% | 7.34% | 564,241,951 | 14,701,344 | 2.54% | 76 | 1336 | 52 |

**What it says.**
1. **At today's level a dictionary pays, and it grows with its size**: zstd 9 with a 1 MiB dictionary makes the span blocks 11.1% (`small`) and 7.3% (`real-wildchat`) smaller net of the dictionary, about 18.8 MB (3.7% of the store) and 14.7 MB (2.5%) by the estimate; 256 KiB gives 7.5% and 4.7% (12.5 MB, 9.3 MB). These agree with F71's offline level 9 on other blocks (11.3%, 7.6%).
2. **Level 6 with a dictionary of 256 KiB or more is smaller than today's level 9 and packs faster than it (direction)**: with 1 MiB, 5.9% (`small`) and 3.5% (`real-wildchat`) smaller than zstd 9 alone (10.2 MB, 7.2 MB of the store), at about 1.3 times its compress speed (170 against 130, 125 against 94 MB per CPU second). Level 9 with 1 MiB packs at about 0.7 to 0.8 times the speed of level 9 alone. Each of these is far from zstd 19 (F72: 3.6 to 5 times the whole load), but no load was timed with a codec.
3. **Level 3 with any dictionary stays larger than today** (2.5% to 10.7% more than zstd 9 alone on the test blocks).
4. **A dictionary of 128 KiB is unsure**: from -3.4% (level 3, `small`) to +4.4% of the same level; F71 saw -2.5% at 112 KiB, level 9. It is not the way the dictionary is loaded: a precomputed dictionary and the raw dictionary given to each block give the same bytes, to the byte (`load-probe-small-on.json`). Use 256 KiB or more.
5. **Reads**: unpacking with a dictionary was 0.76 to 0.93 times as fast as without (direction).
6. **Training**: 12 to 70 s of wall time for one 1 MiB dictionary on 64 MB of samples, 4 threads (direction): work for a background step, not for a commit.
7. **A dictionary per segment costs it once per segment**: `small` has 3 span segments, `real-wildchat` 7. With one 1 MiB dictionary in each segment the level-9 saving falls from 18.8 to 16.7 MB on `small` and from 14.7 to 8.4 MB on `real-wildchat`, and level 6 with 1 MiB keeps only 0.9 MB on `real-wildchat` (arithmetic on the measured bytes: the extra copies; a dictionary trained per segment was not measured).

**What our own codec would need in Tantivy 0.27** (read in its source, `~/.cargo/registry/src/*/tantivy-0.27.0`):
- **The doc store's compressor is NOT pluggable.** `Compressor` (`store/compressors.rs`) and `Decompressor` (`store/decompressors.rs`) are closed enums: none, LZ4, zstd with a level and nothing else. A block is packed by `zstd::bulk::compress_to_buffer(level)` with no dictionary (`store/compression_zstd_block.rs`). The doc store footer keeps one byte for the compressor, and `Decompressor::from_id` PANICS on an unknown id (an older build that meets a new id stops the process; it does not return an error). A dictionary inside Tantivy's own doc store needs a FORK: a new compressor id, the dictionary in the file (a new doc store version: before the skip index, or its id in the 15 spare bytes of the footer), and the merge rule below.
- **Without a fork: a segment plugin.** Tantivy 0.27 has a public `SegmentPlugin` trait (`plugin.rs`; `IndexBuilder::register_plugin`). A plugin owns files of its own in each segment (`SegmentComponent::Custom(<ext>)`), its writer sees every whole document in doc order right after the built-in store (`add_document`, `indexer/segment_writer.rs`: stored fields or not), and it has its own `merge(PluginMergeContext)` with the source readers, the doc id mapping and the target segment. Magpie could keep `input` and `output` out of Tantivy's doc store (indexed, not stored) and pack them in its own file with a dictionary. Every read of a stored span text already goes through one door (`owners::Texts`, `crates/core/docs/agent-pieces.md`), plus the physical copy of a rebuild (`copy_document`) and the scan; the doc store has 44 reads in 9 files in all. The plugin set is fixed when an index is made: `meta.json` keeps `persisted_custom_extensions`, and `open` fails with `MissingPlugin` or `UnexpectedPlugin` when the registered plugins differ (`index/index.rs`): a format change, new stores only (as D211). `zstd` 0.14.5 is already in the tree with `zdict_builder` on (`cargo tree -p magpiedb -e features -i zstd`): training and packing with a dictionary need no new crate, only a direct dependency.
- **Where the dictionary lives.** (a) In each segment's own file: it moves, merges and is deleted with the segment, and it costs one copy per segment (point 7). (b) One dictionary for a generation of segments, kept once: NOT through Tantivy's `Directory`, because `ManagedDirectory` registers every file written by `open_write` and by `atomic_write` and `garbage_collect` deletes each registered file that no living segment lists (`directory/managed_directory.rs`); it would be a folder of Magpie's own, with the dictionary id of each segment in its file and the set in the commit payload, and a dictionary is deleted only when no segment names it.
- **How merges carry it.** Tantivy's own store stacks the blocks of a source segment as they are when it has no deletes, at least 6 blocks and the same compressor, and packs the documents again otherwise (`store/plugin.rs`). Our plugin's merge would do the same with the dictionary id as part of "the same compressor": stack the blocks of a source with the target's dictionary, unpack and pack again the others. A merge runs in the background, off the write path: the place to pay for a dictionary (D213). One plan that keeps the write path as today: a commit writes its segment at zstd 9 with no dictionary (or with the current one); a dictionary is trained from settled segments; a merge packs with it.
- **Privacy.** A dictionary is made of stored text. It is trained on the masked text (D77 masks before the write log), but a purge must also take a purged text out of every dictionary that learned it: train again and pack again the segments that use it, or train only on text that cannot be purged. A dictionary file is never a result file.

**Next step (recommended, no decision taken).** A prototype behind an option, not a default: a span-text plugin that packs `input` and `output` at zstd 9 with no dictionary on commit and with a 256 KiB or 1 MiB dictionary when a merge writes a segment, one dictionary per generation in Magpie's own folder. Its gates: the bytes of a real store (by this estimate -1.6% to -3.7% of the store at level 9 with 256 KiB or 1 MiB; level 6 at merge -1.2% to -2.0% and cheaper to pack), the load time on a quiet machine at most 1.10 times today (the commit path does not change), the merge time and reads of a page and of a trace (unpacking was 0.76 to 0.93 times as fast here), the purge of a text that a dictionary learned, and the crash test. Before it, measure the dictionary on a third data set with text of another kind (an agent run, `real-swe-smith`).

**Limits.** Offline: no codec, no store with a dictionary; the whole-store numbers are estimates from 72% to 78% of the blocks. Speeds are CPU time of the calls on a busy machine, not times of a load, a merge or a read. One machine. Two data sets with few repeats (one made up, one real chat), pieces on only. One split: train and test share no trace-hour, but they are from the same time and the same data set (a dictionary trained on last week's text was not measured). The library is zstd 1.5.6, the store's is 1.6.0 (the same bytes at level 9 on `small`, +0.07% on `real-wildchat`). A dictionary per segment, trained on its own segment, was not measured. The summary blocks (16 KiB, level 3) are not in this run: F71 measured them (15% and 20% with 256 KiB).

**Added 2026-12-03: `real-swe-smith` (agent runs; each model call holds only its new messages), levels 6 and 9, 256 KiB and 1 MiB** (`levels-real-swe-smith-on.json`; `DICT_LEVELS=6,9 DICT_SIZES=262144,1048576 run.sh real-swe-smith`; the same tools, schema 12 on `main` at `103204c`, pieces on; another builder ran: speeds a direction only). Store 338,662,326 bytes, span doc store 97,010,725; 757 real blocks, 531 test (70%); training from 727 of 6,341 trace-hours (341,370 spans: about 54 spans per trace-hour). Asked for 1 MiB, the trainer gave a dictionary of 382,882 bytes (382,883 at level 6) from 67.2 MB of samples: it is the row "382,882".

| zstd | dictionary | test bytes | net vs the same level | net vs level 9 (today) | implied whole store | saved | % of store | compress MB/s per CPU s | decompress MB/s per CPU s | training s |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 6 | none | 69,469,686 | 0 (plain) | -2.31% | 340,905,760 | -2,243,434 | -0.66% | 194 | 2189 |  |
| 6 | 262,144 | 65,628,261 | 5.15% | 2.96% | 335,679,504 | 2,982,822 | 0.88% | 155 | 1905 | 17 |
| 6 | 382,883 | 65,735,664 | 4.82% | 2.62% | 335,953,694 | 2,708,632 | 0.80% | 152 | 1878 | 43 |
| 9 | none | 67,899,468 | 0 (plain) | 0.00% | 338,662,326 | 0 | 0.00% | 121 | 2151 |  |
| 9 | 262,144 | 63,783,558 | 5.68% | 5.68% | 333,043,902 | 5,618,424 | 1.66% | 108 | 2052 | 33 |
| 9 | 382,882 | 63,811,697 | 5.46% | 5.46% | 333,204,844 | 5,457,482 | 1.61% | 110 | 2090 | 58 |

- At level 9 a 256 KiB dictionary saves 5.68% of the span blocks net, about 5.6 MB (1.7% of the store) by the estimate; the larger dictionary did not do better. Level 6 with 256 KiB is 2.96% smaller than level 9 alone.
- So on the three data sets a dictionary at level 9 saves 5.7% to 11.1% of the span blocks and 1.7% to 3.7% of the store (estimates); agent runs with only new messages gain the least: their text is already packed well by zstd alone (the span doc store is 97 MB for 785 MB of block payload).

**Note for `docs/DESIGN-TEXTSTORE.md` (2026-12-03; counts, no times).**
- **Previews by reference, counted** (`results/textstore/page-*.json`, `page.sh`: `disk::page` on schema 12 stores with pieces on; the search word kept as its sha256). A page of the 50 newest traces that read each preview from its span would unpack, with today's 1 MiB span blocks: 1 block, 734,108 bytes on `real-wildchat` (loaded in time order), and 49 blocks, 51,232,839 bytes on `small` (loaded in random time order), against 32 blocks, 526,745 bytes, and 50 blocks, 823,667 bytes, from the summaries today. With 64 KiB blocks: 605,614 and 3,308,537 bytes; with 16 KiB: 502,830 and 855,943. Neither data set has sessions (a session page was 0 rows).
- **Facts of Tantivy 0.27 for a plugin, read for the design** (and correcting a line of F73's codec part, "an open fails"): Tantivy checks the plugin set when an `IndexWriter` is made (`indexer/index_writer.rs`, `validate_plugins`), not at `Index::open`, which restores only the built-in plugins; a custom plugin must be registered again after each open (`Index::register_plugin`). `IndexMeta::list_segment_files` lists the plugin's files of each living segment (`index/index.rs`), so Magpie's `remove_unfinished` keeps them. `IndexMerger::write` merges the plugins before the merge ends (`indexer/merger.rs`, `segment_updater.rs`). On `103204c`, `open_index` refuses another schema from the commit payload before any index writer is made.

**Note 2 for `docs/DESIGN-TEXTSTORE.md` (revision 2, 2026-12-03): step 0, one complete layout of the text store per data set** (`results/textstore/step0-*.json`, `step0.sh`, `step0.py`, `disk::split`; schema 12 on `main` at `103204c`, pieces on; offline, bytes and counts; another builder ran, no times). The span index of a real load split in two: the documents without `input`, `output`, `r_in_end`, `r_out_end` stored again through Tantivy's own `StoreWriter`, and the moved values packed as the design's text file (records, 1 MiB blocks at zstd 9, an index of 12 bytes per block, header, footer), every record read back exactly. A dictionary trained on a segment's own live records only where a merge wrote it with 64 MiB of text or more (D221); which segments a merge wrote, from the commits of the load made again from the data file.

| | `small` | `real-wildchat` | `real-swe-smith` |
|---|---:|---:|---:|
| store today, file lengths | 514,419,625 | 578,941,008 | 338,663,077 |
| commits; final span segments; merge outputs | 17; 3; 1 | 14; 7; 1 | 18; 4; 1 |
| the split, no dictionary: change | +2,399,976 (+0.47%) | +2,461,632 (+0.43%) | -2,069,464 (-0.61%) |
| the policy (a dictionary on the one merge output): change | -13,493,212 (-2.62%) | -5,845,666 (-1.01%) | -8,598,440 (-2.54%) |
| the policy: the store, file lengths | 500,926,413 | 573,095,342 | 330,064,637 |
| a dictionary in every segment: change | -14,196,188 (-2.76%) | -8,436,052 (-1.46%) | -8,969,451 (-2.65%) |
| allocated bytes (`du`) of today's store; over its file lengths | 544,305,152; +5.81% | 617,472,000; +6.66% | 363,876,352; +7.44% |

- **Against Quickwit's 477,106,176 bytes on `small`, which is `du` (allocated bytes) of its index folder (one split and `metastore.json`; `bench/quickwit/run.sh`):** the layout is 23.8 MB above it in file lengths and 53.7 MB above it in allocated bytes (an estimate). By the design's stop rule: **no prototype** (D227, PROPOSED).
- **New: allocated bytes are 5.8% to 7.4% over the file lengths** on this Mac (APFS, 4,096-byte blocks): every file of a finished store is allocated past its end (`allocation-real-wildchat-on.json`: 93 files, about 414 KB each). Neither Magpie's nor Tantivy's directory asks for it. Not measured: whether it goes away later, and on Linux. It is more than the whole saving of the text store.
- **Splitting the texts out costs bytes before a dictionary** on two of three data sets: the fields of one document pack better together.
- Limits: one load per data set (the bench's commits; no delete, no upsert, no sorted index); a merge rule that wrote more big segments would give more dictionaries (the arm "every segment" is the ceiling of that: -2.76%, -1.46%, -2.65%); python-zstandard's zstd 1.5.6 (on the whole documents stored again it gives the store's own bytes within 0.06%).


## F74. The id word lists and Experiment B (one W shared per trace and hour), offline: what each costs and saves

**Status: MEASURED offline for bytes and counts** (`results/f74/`: `run.sh`, `table.py` -> `TABLES.md`, `summary.json`; the tools `disk::idlists` and `disk::shared_w` in `crates/core/src/disk.rs`, ignored tests). **No time**: another builder built gate 4b on this machine. Date: 2026-12-03. Ticket ANU-72. Base: `main` at `12dcf80` (schema 12), branch `t3/f74-idlists-sharedw`. No product change; no query path was changed, so no answer of a changed store was checked. One machine.

**In plain words.** Three id indexes are written and never read as terms, or are a copy: dropping them saves 1.6% of `small` and 1.7% of `real-wildchat`, with no change to how anything is read. The span id's own index is 3.3% of `small`; it can go too, but then a look-up of a span reads every span of its trace. A shorter form of an id (a 64-bit number in place of the text) saves almost nothing: most of a word list is the data of each word, not the word. Experiment B (one W shared by the spans of an hour) saves 1.5% to 42% of W, short of its own gate of 50% on every data set, and a common word then reads more: the members of every group with the word (1.05 to 3.2 times today's W entries), or one `r_piece` look-up per piece (1.7 to 3.6 times).

**How.** Each data set (`small`, `real-wildchat`, `real-swe-smith`) loaded with pieces on and the default doc store; `disk::parts`; then:
- `disk::idlists`: for each real segment of the span index, its live documents' `trace_id`, `span_id`, `parent_span_id` put into one segment in memory in each form (the terms as today, the column alone, a term of a 64-bit hash, a term of a 64-bit hash of the pair (trace id, span id), the span id as a number), and Tantivy 0.27's bytes per field. **The forms "as today" give the store's own bytes exactly** (word list and span list of `span_id`, `trace_id` and `parent_span_id`, on all three sets: `summary.json`, `_check_*`). The traces index's id fields from the store's own space usage.
- `disk::shared_w`: today's W from the store; H1: one document per (trace number, hour) of the spans with W in a segment, its words the union of their W, plus a stored blob with the members and, for each word, its members (a bitmap or a list, the smaller); H2: one document per pointed piece (`r_piece`) with the words of the piece (the plain analyzer on the owner's value) and the piece number as a column, membership by `r_piece` and the recipe columns, which the store has. Each built per real segment in memory (zstd 9, 1 MiB blocks). **Check: every word of W of a span is a word of one of its pointed pieces of that field** (0 misses on all three sets): H2 is exact. Read counts for 10 sample words per class (the most common words of W, 10 in the middle, the 10 rarest; only hashes kept).

**Where each id is a term** (read on `12dcf80`):

| field | used as a term by | lossless alternative and its cost per look-up |
|---|---|---|
| `span_id` (span index) | always together with `trace_id`: `get_span` (`export.rs`), `find_copies` (previews, `stored_texts`, the copy order of gate T, `query.rs`), the delete of an upsert's old version (`Writer::apply`), row 2 of 3.7 (`Writer::row2`), the roots of `score_agg`; the server's `GET /v1/traces/{id}/spans/{span_id}` and the packages call `get_span` | (a) a term of a hash of the pair, checked against the two columns: one term look-up for two, a check of two column values per hit; a hash that never changes is part of the format. (b) no term: the trace's term, then the `span_id` column of each span of the trace: 9.0, 3.8, 56.6 values on average (p99 16, 16, 172; most 19, 60, 240); a trace of 100,000 spans (F45) reads 100,000 per look-up, also in the delete of each upsert at a commit |
| `trace_id` (both indexes) | every read by trace (`get_trace`, export by trace, the trace filter, scores), the deletes (`delete_term` in both indexes), the joins (`trace_nums`) | a term of a hash, checked against the column: deletes by term become deletes by a checked query (a collision must not delete another trace) |
| `parent_span_id` (span index, stored and term) | **no query** (the export reads its stored value) | drop the terms, keep it stored: no cost |
| `tr_id` (traces index, summaries) | the trace filter of lists, `find_traces` joins, `trace_nums`, the delete of a summary and of traces by id, `score_agg` | **a copy of `trace_id`, which the summary also has as a term**: drop `tr_id` and find a summary by `trace_id` and `doc_type` 1 (a trace id's list in the traces index holds its summary and its scores): one column check per hit, 6 call sites and one test |
| `tr_root_span_id` (traces index, column and term) | **no query as a term** (read from its column) | drop the terms, keep the column: no cost |
| `user_id`, `session_id`, `name`, `kind`, `model`, `tr_user`, `tr_session`, `tr_name` | filters and deletes by user or session | small (under 6 KB of word list each on `small`): nothing to win |

**Bytes saved, each alone, against the store with pieces on** (gap columns: `small` only; Quickwit's 477,106,176 bytes are `du` of its index folder (F73 note 2); its own file lengths are NOT measured, so the file-length gap is Magpie's file lengths minus Quickwit's `du`, a floor of the true gap; the `du` gap takes `small`'s measured `du` of 544,305,152 bytes (F73 note 2) minus the same bytes, an estimate):

| idea | small | % | real-wildchat | % | real-swe-smith | % | small: gap to Quickwit at file lengths | small: gap at du (estimate) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| parent_span_id: drop its terms (kept stored) | 2,689,450 | 0.52% | 2,936,278 | 0.51% | 532,891 | 0.16% | 34,619,889 | 64,509,526 |
| tr_root_span_id: drop its terms (column kept) | 1,931,124 | 0.38% | 2,576,642 | 0.45% | 133,295 | 0.04% | 35,378,215 | 65,267,852 |
| tr_id: drop the duplicate (summaries found by trace_id and doc_type) | 3,433,855 | 0.67% | 4,564,429 | 0.79% | 232,250 | 0.07% | 33,875,484 | 63,765,121 |
| span_id: a term of a 64-bit hash of (trace id, span id) in place of its terms | 1,259,654 | 0.24% | 174,253 | 0.03% | 281,047 | 0.08% | 36,049,685 | 65,939,322 |
| trace_id: a term of a 64-bit hash in place of its terms (span index) | 1,503,299 | 0.29% | 1,841,630 | 0.32% | 113,521 | 0.03% | 35,806,040 | 65,695,677 |
| span_id: no terms (the trace's term, then its span_id column) | 16,892,270 | 3.28% | 9,708,095 | 1.68% | 7,264,645 | 2.15% | 20,417,069 | 50,306,706 |
| Experiment B, H1: W shared per trace and hour, exact membership | 12,780,464 | 2.48% | 2,232,153 | 0.39% | 5,565,944 | 1.64% | 24,528,875 | 54,418,512 |
| Experiment B, H2: W as the words of each pointed piece (membership by r_piece) | 14,839,824 | 2.88% | 279,411 | 0.05% | -5,330,683 | -1.57% | 22,469,515 | 52,359,152 |
| no W at all (found at query time from positions, o_in and r_piece) | 35,104,850 | 6.82% | 18,933,750 | 3.27% | 18,066,544 | 5.33% | 2,204,489 | 32,094,126 |

| sum of disjoint fields (arithmetic, not one measured store) | small | real-wildchat | real-swe-smith | small: gap at file lengths | small: gap at du (estimate) |
|---|---:|---:|---:|---:|---:|
| the three lossless drops with no read change | 8,054,429 (1.57%) | 10,077,349 (1.74%) | 898,436 (0.27%) | 29,254,910 | 59,144,547 |
| + span_id pair hash | 9,314,083 (1.81%) | 10,251,602 (1.77%) | 1,179,483 (0.35%) | 27,995,256 | 57,884,893 |
| + span_id no terms | 24,946,699 (4.85%) | 19,785,444 (3.42%) | 8,163,081 (2.41%) | 12,362,640 | 42,252,277 |
| + span_id no terms + no W | 60,051,549 (11.67%) | 38,719,194 (6.69%) | 26,229,625 (7.75%) | -22,742,210 | 7,147,427 |

**What gate 4's fast search would read instead of W** (design 6.2 to 6.7: a word is the union of its lists in `input`, `w_in`, `output`, `w_out`; a long phrase (part D) tests the spans with every word in the own text or W). Counts for the sample words:

| read counts, sums over 10 sample words of W (hashes in shared-w-*.json) | class | today: W entries | H1: groups; members decoded | H2: piece documents; r_piece entries | no W: owner documents to read positions |
|---|---|---:|---:|---:|---:|
| small | middle | 870 | 482; 1,381 | 605; 932 | 605 |
| small | most_common | 483,604 | 278,452; 756,350 | 512,645; 826,571 | 486,833 |
| small | rare | 10 | 10; 27 | 634; 1,079 | 634 |
| real-wildchat | middle | 20 | 20; 23 | 228; 231 | 190 |
| real-wildchat | most_common | 236,391 | 232,851; 247,378 | 483,754; 493,000 | 250,967 |
| real-wildchat | rare | 10 | 10; 14 | 10; 10 | 10 |
| real-swe-smith | middle | 20 | 20; 1,360 | 30; 30 | 20 |
| real-swe-smith | most_common | 280,457 | 57,634; 889,304 | 892,151; 1,020,151 | 437,212 |
| real-swe-smith | rare | 10 | 10; 134 | 11; 29 | 11 |

- **H1** (per trace and hour): a word's list gives groups, and each group's stored blob must be read and unpacked to find its members, then their documents: a doc store read in the middle of a search; for the most common words 1.05 to 3.2 times as many members as today's W entries. **H2** (per pointed piece): a word's list gives pieces, then one `r_piece` look-up per piece and a check of the recipe column for the field: for the most common words 1.7 to 3.6 times today's entries in `r_piece`, plus the piece documents. **No W**: the positions of the word in each owner document, the piece boundaries from `o_in`, `o_out`, then `r_piece`: 1.0 to 1.6 times today's entries, each a positions read and a column walk. The reader state of 6.7 (the words that only the words field has) changes with each form; the count of a word (`Weight::count`) can no longer be the sum of list lengths.

**What it says.**
1. **Free bytes: 8.1 MB on `small` (1.57%), 10.1 MB on `real-wildchat` (1.74%), 0.9 MB on `real-swe-smith` (0.27%)**, lossless and with no read change: the terms of `parent_span_id` and of `tr_root_span_id` (no query uses them) and the duplicate `tr_id`. The third needs 6 call sites (and one test) to find a summary by `trace_id` and its `doc_type`. A schema change (13).
2. **A shorter form of an id saves almost nothing**: a 64-bit hash in place of the span id's text saves 8.7% of its word list on `small` (14,511,836 to 13,249,837 bytes) and 2% on `real-wildchat`; of the trace id's, 46%, but that is 1.5 MB. Tantivy's word list keeps data for each word (where its list is, how long it is), and that is most of its bytes.
3. **The span id's own terms are the one big id cost: 16.9 MB on `small` (3.28%), 9.7 MB (1.68%), 7.3 MB (2.15%).** Without them every span look-up walks its trace: cheap for these data sets (3.8 to 56.6 spans), not for a big trace (F45), and the delete of an upsert's old version runs in every segment at each commit. Not without a rule for big traces.
4. **Experiment B is a no-go by its own gate** (the brainstorm: at least 50% of W, net, on both targets): H1 saves 36% (`small`), 12% (`real-wildchat`), 31% (`real-swe-smith`); H2 42%, 1.5%, and is 30% LARGER on `real-swe-smith` (a piece is pointed to by few spans there, so its words are written once per piece and the piece documents add their own lists). Both read more for a common word.
5. **Against Quickwit on `small`**: the free bytes leave 29.3 MB at file lengths (a floor) and 59.1 MB at `du`; with the span id's terms gone too, 12.4 and 42.3 MB. Only with W gone as well (60.1 MB in all) are `small`'s file lengths (454.4 MB) under Quickwit's 477.1 MB of `du`; whether under Quickwit's own file lengths is not known (not measured); at `du` it is still 7.1 MB over (estimate). And that keeps no fast word search over pointer texts.

**Limits.** Offline: the bytes of fields built per real segment, not a changed store; the sums are of disjoint fields, not one measured store. No query path was changed, so no answer was checked with a form in place. Read counts are counts of list entries and documents, not times. One load per data set (no upserts, no deletes, no big trace). The hash is std's SipHash with its fixed keys: only the size of a word list of such numbers is measured; a product needs a hash named for ever. Quickwit's own file lengths are not measured.

## F75. Pieces, build step 3, gate 3c: a text that did not change keeps its part, and the updates of the live scenario rewrite no hour

**Status: BUILT, TESTED and COUNTED. Not timed** (other builders shared this machine all day: no time is in the files of this section). Date: 2026-12-03. Base: `main` at `12dcf80`. Branch `t3/1f765fb0`. Design: `docs/DESIGN-PIECES.md` version 7, 3.6 and "Gate 3c". Decisions D240 to D245. One machine (macOS, Apple silicon).

**In plain words.** With pieces on, a span that other spans point to was often written again with the same text: a parent span at its start and again at its end, or any update of an end time or of the tokens. Before this change the store then wrote the whole hour of that trace again, with no pointers, and the hour stayed that way ("PLAIN"). Now a text that did not change keeps its piece numbers: the store checks that the text is the same and that its table still knows every piece of it, and writes the new version with the same piece fields. In the live scenario of the bench (every span written two times) the store with this change rewrites no hour at all, where the code before rewrote 79% of the trace hours; the store is 2.9% smaller than before and 5.8% smaller than with pieces off, and its export is the export with pieces off, line for line.

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The hash of a text | `span.rs` `to_doc`, `plan.rs` `CutText::hash`, `Table::texts` | `PieceHasher::text` (the identities of the pieces in order and the end bytes), made with the cut on the caller's thread; the table keeps it for each text it learned whole, by the text's first own number, and lets it go with the run (`lose`) and with the hour (`make_plain`) (D240) |
| The trial and the keep | `plan.rs` `trial`, `keep`; the plan split into `classify`, `numbers`, `finish` | 3.6 point 3 on a list of its own, with "a piece whose entry has a number of the old own run is own": nothing in the table changes and no number is taken. A kept text gets its old run and recipe, and its values, end bytes, W, stitches and preview are made again from the text that came (D241, D242). The plan of a new text is the plan of before: `the_plan_is_the_reference` passes unchanged |
| The candidates | `store.rs` `Writer::apply` | One live copy of the span id with its piece part known, in the span's own hour, of a trace that shares, with own pieces and a new text that is cut, the option on after the guard of the numbers: the text is not lost by row 1; its trial runs when every other hard case of the span is known and the hour is clean; a failed trial loses its run then (row 1), and the trials run again; kept texts are put in first (D241) |
| Counts | `testing::PIECE_NAMES` 20 to 23 | texts kept, their bytes, texts with the hash of their old text whose trial failed, texts with the hash of a text of one of two or more copies (D243) |
| Tools for the counts | `magpie-stress updates` and `soak` with `--pieces`; `magpie-bench live` with `MAGPIE_BENCH_REOPEN_AT`; `magpie-bench reimport` | D245; `updates --pieces` leaves out its count of the word `result` (the first runs failed on it: the long texts of `--pieces` are made of a word list that has it, also in inputs; every span still compared equal) |

**The tests, and how each failed before.** "Before" is planted bug 0 of 3c: the code before this change in what it writes (no text is kept). Every test of a kept text gets a control store with pieces off and the same calls, and checks I1 to I3 on what the index says after each commit (`tests/shared/invariants.rs`).

| Test | Before (bug 0) | Now |
|---|---|---|
| `tests/pointers.rs`: `the_parent_pattern` (the root and then three children with pointers at their end: every input keeps the same part, numbers, values, W, stitches, compared field by field), `a_retry_keeps_every_text` (both texts, in a commit of its own and in the batch of the old version; then a pointer to the span itself whose trial fails), `a_text_that_differs_in_a_copy_is_not_kept` (then kept when the same text comes), `an_equal_hash_is_not_an_equal_piece` (its new part: the hash of a text in one batch, over two batches, unequal lengths), `a_failed_trial_runs_the_other_again` | FAILED (5 tests) | pass |
| `tests/pieces.rs` `next_piece_survives_a_reopen` (the same texts again take no number; other texts take new ones) | FAILED | pass (the core suite found that its old form asserted the rule of 3b-2) |
| `tests/model.rs` `model_cut`: the floors of gate 3c (texts kept, at least 50; the hash of a text of one of two copies, at least 8; texts to a dirty hour, at least 40) | FAILED (no text kept) | pass: in a run of `model_cut` alone 115 texts kept, 18 not kept for two copies, 0 trials failed; the shapes of 12.1 that the generator already makes (the parent pattern 22 times, a move to another hour 36 times; most other updates of the model change no text) |
| `tests/pointers.rs`: `a_kept_text_next_to_a_hard_text`, `a_text_is_not_kept_with_two_copies`, `a_text_is_not_kept_over_an_hour_line`, `a_trace_that_does_not_share_keeps_no_text`, `kept_owner_at_piece_number_exhaustion` (now with a kept text in reach: the new output needs one number and two are left), and the unit test `plan::tests::failed_keep_has_no_side_effects` | pass (they hold the cases where no text may be kept; each is held by its own planted bug, below) | pass |

**Planted bugs** (`results/planted-bugs-anu72-step3.jsonl`, step "3c": `results/anu72-step3/plant-3c.py`, in a scratch copy; runs `pointers`, `model` (`model_cut`, `model_rebuild`), `unit` (`plan::tests`), `pieces` (`next_piece_survives_a_reopen`); two runs, the first stopped by a time limit of the session after bug 2: bug 0 ran again with the run `pieces`; bugs 1 and 2 at `5691362`, the others at `d98a7f0`, the code of `src/` the same at both). 12 bugs, **10 caught, 2 not caught** in this round. Bug 7 has no path of its own (D244); bug 8 has one, and is caught since the review (below).

| n | Bug | Caught by |
|---|---|---|
| 0 | the code before gate 3c in what it writes: no text is kept | 5 tests of `pointers.rs`, `model_cut`, `next_piece_survives_a_reopen` |
| 1 | a text is kept when only its entries agree: no hash of the text | `a_text_that_differs_in_a_copy_is_not_kept` (by its count: nothing points to a copy, so no read shows it), `an_equal_hash_is_not_an_equal_piece`, `an_own_only_text_in_a_new_order`, `failed_keep_has_no_side_effects` |
| 2 | a text is kept with two live copies (of the first copy, and that text of the other copies is not lost) | `a_text_is_not_kept_with_two_copies`, `model_cut` |
| 3 | a text is kept over an hour line | `a_text_is_not_kept_over_an_hour_line` (only with the test hook of a piece hash with no hour: the hour is in the identity of a piece) |
| 4 | a text is kept in a trace that does not share: planted as the rule of 3.4 that holds it (a trace that was not in the cache gets a new table) | `a_trace_that_does_not_share_keeps_no_text`, `a_chat_reads_back_and_holds_the_invariants`, `crossing_trace_cache_limit`, `uncached_plain_trace_never_restarts_sharing`, `model_cut`, `next_piece_survives_a_reopen` |
| 5a | a kept text gets only its numbers, not its values again | 4 tests of `pointers.rs`, `model_cut`, `model_rebuild`, `failed_keep_has_no_side_effects` |
| 5b | a kept text gets its numbers and values, not its W or its stitches again | `a_retry_keeps_every_text`, `the_parent_pattern`, `model_cut`, `model_rebuild` |
| 6 | the guard of the numbers runs after the keep: a text is kept while the option acts as off | `kept_owner_at_piece_number_exhaustion` |
| 7 | a text is kept in an hour that is dirty: the trials run in a dirty hour | NOT CAUGHT: no path. A dirty hour is PLAIN at its mark (`make_plain`), so the trial has no table and fails, and the loss of its run is proved in a PLAIN hour. The guard of it is planted bug 11 of 3b-2 (make_plain does nothing: caught, below) and the case "a PLAIN hour: no trial" of `failed_keep_has_no_side_effects` |
| 8 | the old text in memory (a span of this batch) is not compared | NOT CAUGHT in the first round, and wrongly called "no path" here. CORRECTED after the review: a changed COPY of the old text hits the entry of its original outside the old run and is a copy again at its place, so the trial passes; only the compare of the whole text refuses it. Caught since by `a_copy_that_differs_in_one_batch_is_not_kept` (step "3c, after the review") |
| 9 | a failed trial does not lose its old run | 9 tests of `pointers.rs` |
| 10 | the trials do not run again after a failed trial lost its run | `a_failed_trial_runs_the_other_again`, `a_retry_keeps_every_text` |

**The planted bugs of 3b-2 and of D170 again, on this code** (the rule of `agent-pieces.md`: a change of `plan.rs` and of the 3.7 code). `results/anu72-step3/plant-3b2-at-3c.py` runs the list of `plant-3b2.py` and makes each edit only before the test module of `plan.rs` (since D170 the reference plan of the tests has the old lines; the old script was stale there), with the code of now for 15a, 15b and 22; `plant-d170.py` unchanged. Steps "3b-2 again at gate 3c" and "D170 faster plan, again at gate 3c" in the same file. **3b-2: 24 of 24 caught** (1 to 4 at `87725af`, 5 to 22 at `d98a7f0`; the code of `src/` is the same at both). **D170: 8 of 8 caught** (at `d98a7f0`). The code put back passed after each run.

**The counts of 4.3, before (the code of 3b-2: `main` at `12dcf80`) and after (this change), with pieces on** (`results/anu72-step3/counts-3c.sh`, `counts-3c/*.json`, the table by `counts-3c/table.py` -> `table.json`; counts and bytes only, every time field left out). `small` has 809,982 spans, 873,324,343 bytes of input and output text and 90,524 trace hours (counted from `data/small/spans.ndjson`). "Hours rebuilt" are the trace hours that end PLAIN.

| Run | | upserts | texts kept (MB) | hard cases row 1 / row 2 | trace hours rebuilt (of all) | documents a rebuild wrote (per upsert) | text a rebuild wrote whole (of the text) | later texts to a PLAIN hour (MB) | texts whole: the trace does not share (MB) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| live, `small` | before | 1,619,964 | 0 | 71,423 / 0 | 71,423 (78.9%) | 400,294 (0.247) | 320.2 MB (36.7%) | 534,639 (759.3) | 0 |
| | after | 1,619,964 | 329,457 (546.1) | 0 / 0 | **0** | **0** | **0** | 0 | 0 |
| live, `small`, a reopen after half of the upserts | before | 1,619,964 | 0 | 71,392 / 18 | 71,410 (78.9%) | 402,698 (0.249) | 322.4 MB (36.9%) | 532,067 (755.3) | 1,337 (1.9) |
| | after | 1,619,964 | 329,003 (545.1) | 0 / 23 | 23 (0.03%) | 166 (0.0001) | 0.16 MB (0.02%) | 0 | 1,320 (1.9) |
| `magpie-stress updates --pieces` (120 s) | before | 177,853 | 0 | 503 / 0 | 503 (12.3% of 4,074) | 14,328 (0.081) | 43.1 MB | 6,588 (17.1) | 0 |
| | after | 178,068 | 57,966 (162.0) | 0 / 0 | **0** (of 4,075) | **0** | **0** | 0 | 0 |
| reimport, `small`, pass 1 (a new store) | before, after | 809,982 | 0 | 0 / 0 | 0 | 0 | 0 | 0 | 0 |
| reimport, pass 2 (every span again after a reopen) | before | 809,982 | 0 | 0 / 144,705 | 79,507 (87.8%) | 735,634 (0.908) | 814.6 MB (93.3%) | 0 | 103,629 (66.5) |
| | after | 809,982 | 0 | 0 / 144,705 | 79,507 (87.8%) | 735,634 (0.908) | 814.6 MB (93.3%) | 0 | 103,629 (66.5) |
| `magpie-stress soak --pieces` (120 s, writes only) | before, after | 0 | 0 | 0 / 0 | 0 | 0 | 0 | 0 | 0 |

The share of the text bytes in PLAIN hours: in the live scenario 36.7% of the text was written again whole by rebuilds before, and the later writes into those hours another 759.3 MB whole; after: none. The store of the live scenario: 635,334,859 bytes before, **617,125,597 after**, 655,032,849 with pieces off (on / off: 0.970 before, 0.942 after). With the reopen: 621,996,050 before, 609,860,477 after. The reimport: 545.9 MB after pass 1 and 567.9 MB after pass 2, before and after alike (a few KB apart).

**The export and the answers.** The export of the live store of this change is the export of a live store with pieces off: 809,982 lines, 1,227,309,445 bytes, 0 places that differ (`counts-3c/same-export-live-small.json`, `disk::same_export`). Its answers Q1 to Q8: all right (`live-small-after-answers.json`, one run of each query). Both `updates` runs and both `soak` runs pass their own checks (every span of every trace compared).

**STOP RULE (4.3): not hit.** In the live scenario and in `updates`: 0% of the trace hours end PLAIN (rule: 5%), 0 documents more than the upserts made (rule: 5%), and no commit has a rebuild in it, so the rule of the commit time has nothing to compare (not timed). Before this change both runs were far over the first two rules (78.9% and 12.3% of the trace hours; 0.247 and 0.081 more documents per upsert).

**What 3c does not change, and what is next.** (1) A second import (and any update in a NEW process: after a restart, or of a trace that left the cache) does not share (3.4), so 3.6 does not apply: row 2 finds a pointer for 144,705 upserts of a second import of `small`, and 87.8% of its trace hours end PLAIN, with 93.3% of the text written again whole, as before. The extra loads of F68 (9.35% of the text in PLAIN hours) are of this kind. The store stays correct and smaller than with pieces off only while the first load holds; how to keep sharing over a restart (the hash of a text is in memory only, D92) is a design question for the main session, with the numbers here. (2) The restart in the middle of the live scenario: 23 trace hours (0.03%) end PLAIN, and 1,320 texts of the traces that were open at the reopen are written whole.

**What differs from the design.** (1) The hash of a text is in the table, not on `SpanFact` (D240). (2) A text of pointers only has no own run: it is planned again, to the same part, and is not counted as kept. (3) The tests are in `tests/pointers.rs` and `plan::tests` (D164), not `tests/pieces.rs`; `failed_keep_has_no_side_effects` is a unit test of `trial` and `keep`, and its second half ("a span with one kept text and one hard text") is `a_kept_text_next_to_a_hard_text`. (4) No count of a text in another hour (D243). (5) Two planted bugs of the design have no path of their own (D244, above). (6) The trials run after every other hard case of the span, and a failed trial loses its run then (D241): a lost run can hold the pieces of the other text of the span. (7) The compare of the whole old text in one batch is needed (a changed copy, bug 8; corrected after the review). (8) The measurement tools of D245.

**Suites** (this checkout, code `d98a7f0`; the later commits change the stress tool, docs and result files; each result read from its log). `cargo check --workspace --all-targets`: 0 warnings (also on the final code). `cargo test --release -p magpiedb --no-fail-fast -- --test-threads=4`: 331 passed, 0 failed, 20 ignored. The same with `--features pieces-default`: 331 passed, 0 failed, 20 ignored. `cargo test --release -p magpie-server`: 66 passed, 0 failed, 9 ignored; with `--features magpiedb/pieces-default`: 66 passed. `bench/magpie/run.sh dev zstd9-b1048576`, `... live`, and both with `PIECES=1`: every answer right (22 and 8 checks). `python3 docs/agents/check-split.py`: it EXITED 1 on this branch and on its base `12dcf80` (root + `crates/core/AGENTS.md` 25,039 bytes since the facts of F73, over 24,576); the first text here said "pass" from its last line, not its exit code. After the review the fact of F73 about the doc store's compressor moved to `docs/agent-storage.md` ("Doc store"): 24,310 bytes, exit 0. `magpie-stress crash --pieces --n 20` on the core code of this change (the start and the end version of a span bring the same input, so texts are kept between kills): `--durability disk`, `os`, and `disk --big-from 2`: 20 kills each, 0 of 196, 220 and 137 acknowledged writes lost, pass (`counts-3c/stress-crash-pieces-*.json`, times left out).

**After the review** (Codex Astra, 2026-12-03, of `12dcf80..c805db0`: merge, 0 to fix now, 3 for later; all three done here). (1) Two kept texts of one span: the input was finished first, and its pointers into the kept output saw the output's entries at the place of the version before, so POINTED was set, never cleared, and a later change of the output rebuilt the hour (D159). Fixed: `plan::adopt` gives every kept text of a span its place before either is finished (D241). Test `two_kept_texts_of_one_span_set_no_pointed` (the review's sequence) FAILED before (one hard case of row 1, one rebuild) and passes now; planted bug 11 (no adopt) is caught by it. (2) D244 said that planted bug 8 had no path: false. A changed copy of the old text hits its original outside the old run and is a copy again at its place, so the trial passes; the compare of the whole old text in one batch refuses it. Test `a_copy_that_differs_in_one_batch_is_not_kept` (one batch, a hook that makes the hash of a piece blind to case); planted bug 8 is caught by it. D244, `agent-pieces.md` and the table above are corrected. (3) The limits no longer say that the crash test with `--pieces` was not run. Planted bugs 8 and 11 at `030f854`: both caught, the code put back passed (`results/planted-bugs-anu72-step3.jsonl`, step "3c, after the review"); so gate 3c has 13 planted bugs, 12 caught, bug 7 with no path of its own. The open point of the second import is a decision of the main session: gate 3d on paper (`docs/DESIGN-PIECES.md`, D246 to D249, PROPOSED, not built).

**Limits.** One machine, busy with other builders and with this work's own runs: nothing here is timed, and the time of a commit with and without rebuilds (the third clause of the stop rule of 4.3) is not measured. The live scenario and the reimport are of `small` only (synthetic text, written in random time order, F28); `updates` and `soak` are 120 s each. A forced collision of the hash of a text over two batches keeps the old part (D242, the limit of D171): the test writes it down. The memory of `Table::texts` (one entry for each text with own pieces of a trace that shares, at most one for each entry of the table) is not counted in the weight of the cache. Not run: Node and Python (no code of theirs changed; the server ran), S3 (credentials).

## F76. Gates D and F of the upgrade design: every open refuses a store of another format version before it changes a byte, and three release fixtures of format 12

**Status: BUILT. No times** (not measured: the time of one open with the door, and of 1,000 small stores opened in a row; a quiet machine is needed, the main session times them). Date: 2026-12-03. Ticket ANU-82 (part A of `docs/DESIGN-UPGRADE.md`, gates D and F; gate T is F66). Base: `main` at `12dcf80`. Commits `34af7b6` (gate D), `ad8267d` (gate F), `1e58a02` and `6c8f42c` (the tests of the server and of S3). Decisions D250 to D255. One machine (macOS, Apple silicon, AC power), busy with other builders: no time of these runs is a result.

**In plain words.** A store now says which format it has in a small file, `store.json`, as well as in its commits. Every way to open a store reads that number FIRST: the library (writer, read-only, `open_on`), `magpie-server` (`--dir`, `import`, each tenant of `--tenants-dir`), the S3 writer (its start and its download) and the S3 reader. A store of another number is refused with both numbers and what to do, and not one byte of its folder or of its bucket changes. On `main` a refused writer had already deleted the files of its spool, and the S3 writer had written its note and a new manifest. So the first release can refuse the stores of every later release, which is a thing a published build cannot learn later. Three small stores of today's format are now in the repo, with their expected answers: every later build must open them and give those answers.

### 1. What was wrong on `main`, each seen to fail

The core and server tests were run on `main` at `12dcf80` with the new test files copied in (logs `/tmp/gate-d-before-core.log`, `/tmp/gate-f-before-core.log`, `/tmp/gate-d-before-server.log`, not results). The S3 tests were run with the S3 code of `main` and only the test hooks added (`magpie_s3::testing`), on the core of gate D (`/tmp/gate-d-before-s3.log`).

| Refusal | Test | On `main` | Now |
|---|---|---|---|
| A store whose record, span payload or traces payload says another number (higher or lower), or whose record has an unknown field or another format | `compat.rs` `a_refused_open_changes_nothing` (9 cases x writer, read-only, `open_on`; every file hashed before and after, a file in `spool/`) | FAILED, 66 problems: a writer emptied the spool before it read the payloads (the fault the review of schema 12 proved), and `store.json` was not read at all (all three ways opened a store whose record said 13) | passes |
| A folder with files and no record | `compat.rs` `a_folder_that_is_not_a_store_is_refused` | FAILED, 7 problems: a writer made a store in a folder with `notes.txt`; a store with no record opened | passes |
| The record of a new store is written before its indexes | `compat.rs` `a_new_store_writes_its_record_first` (held at the first `meta.json`) | FAILED: `(record, span index, traces index) = (false, false, false)` | passes |
| A log file of another form (`wal/00000000000000000007.log2`, `.wal`, `.log.tmp`) | `compat.rs` `a_log_file_of_another_form_stops_the_open` | FAILED, 12 problems: passed over with no word (its records would be lost), and the spool went | passes; `.DS_Store`, `notes.txt`, `DAMAGED.old` and a name of 19 digits are still passed over |
| The fixture of a later build | `fixtures.rs` `every_open_refuses_the_newer_fixture_and_changes_no_byte` | FAILED: `spool/00000000000000000099.log is gone` after a writer open | passes |
| `magpie-server --dir`, `import`; a tenant of `--tenants-dir` | `crates/server/tests/compat.rs` (2 tests; the next number, and the fixture) | FAILED, both: `spool/00000000000000000099.log is gone` | pass |
| The S3 writer: (a) a folder of a later build that owns the bucket, (a2) the same folder on an empty prefix, (a3) the fixture, (b) an empty folder and a manifest of a later build, (c) a manifest of a later build in the SECOND round | `s3.rs` `prepare_changes_nothing_for_a_store_it_refuses` | FAILED at (a): `s3-writer.json changed` (and a claim manifest was made) | passes: no note, no download, no manifest |
| `magpie_s3::restore` of a manifest of a later build | `s3.rs` `restore_refuses_before_the_first_byte` | FAILED: the restore ran | passes: the folder is not even made |
| The S3 reader and a manifest of a later build | `s3.rs` `a_reader_keeps_its_manifest_and_says_why` | FAILED: the reader showed manifest 3 | passes: it keeps manifest 2, answers from it, `refused` says why; a new reader is refused and makes no cache dir |
| The flush order of a restore | `s3.rs` `a_restore_keeps_its_mark_until_the_store_is_whole` | FAILED: steps `make mark, download files, write traces/meta.json, write meta.json, flush folder, remove mark` | passes: `make mark, flush mark, flush folder, download files, write traces/meta.json, write meta.json, flush traces/, flush folder, write record, remove mark, flush folder`; a download that fails in the middle leaves the mark and no record, every open refuses the folder, a second run finishes it |
| L3: a delete that changed something is in a commit of both indexes when it returns; a delete by filter that matched nothing waits in the tail and changes nothing at the next open | `compat.rs` (2 tests) | passed (true on `main`: they guard it now) | pass |

One more fault, found by an old S3 test after the first code of the door: `a_folder_and_its_bucket` leaves half a `meta.json` in a folder with the mark of a download, and the door refused that folder. A folder with the mark is not a store yet (the download writes both `meta.json` again from a manifest that passed the door), so the door does not read its `meta.json` (D251).

### 2. The fixtures (gate F)

`testdata/stores/`, made by `make_the_fixtures` (an ignored test of `crates/core/tests/fixtures.rs`), 204 files with `SHA256SUMS`. File lengths (`find testdata/stores/<fixture> -type f -exec stat -f %z {} + | awk '{s+=$1} END {print s}'`): `v12-clean` 142,820 bytes, `v12-damaged` 138,742, `v12-newer` 100,140 (the maker fails above 307,200). `damaged`: the traces index at record 21, the span index at 17, records 18 to 21 in the log (a delete by filter that matched nothing, spans, an upsert, scores), and a cut record at the end of the last log file. `expected.jsonl` has 23 lines (spans and scores), `expected-traces.jsonl` 14 (7 traces, previews of 200 and 201); the expected files of `clean` and `damaged` are the same bytes, so the stop between the two commits loses no accepted write. Two runs of the maker gave the same expected bytes (`fixtures_are_what_their_seed_makes`, in each run of the suite).

### 3. Planted bugs

19 bugs planted one at a time (`results/planted-bugs-gate-d.jsonl`, by `results/gate-d/plant.py`, at `6c8f42c`, in a checkout of their own): **all 19 caught.** The door: the spool emptied before the door (caught by `compat`, `fixtures` and the server tests), only the span payload asked, the record not asked, an unknown field of the record let through, a store made in a folder with files, the record written after the indexes, `open_on` that does not read the record; the log (L2): a name of 20 digits with another ending passed over, any other name in `wal/` (a `.DS_Store`) stops the open; S3: `prepare` with no local door, `prepare` with the door in its first round only, `restore` with no door, `Reader::update` that shows a manifest before the door, `Reader::open` that makes its cache dir first, the mark of a restore removed before the record, `traces/` not flushed, the mark not flushed before the download; the fixtures: the maker with no copies of other content, `expected-traces.jsonl` with previews of 200 only. Not planted: "the probe before the door" (no test sees the probe), "a read-only open makes a file" (no code path to plant it in; `a_refused_open_changes_nothing` hashes the folder after each read-only open), "the test compares counts" (a bug of a test). The planted code of bug 13 did not compile at the first try; it was fixed and bugs 13 to 19 ran again.

### 4. The suites (at `6c8f42c`)

- `cargo test --release -p magpiedb -- --test-threads=4`: 336 passed, 0 failed, 21 ignored (with `compat.rs` 6 and `fixtures.rs` 5 + 1 ignored, the maker).
- `cargo test --release -p magpie-server`: 68 passed, 0 failed (its S3 file says SKIPPED there); with MinIO (`MINIO_BIN=/tmp/magpie-anu67/minio S3_TESTS=require cargo test --release -p magpie-server --test s3`): 13 passed, 0 failed.
- Node (`npm ci && npm run build && npm test`): 281 passed, 0 failed. Python: 27 tests OK. `cargo check --workspace --all-targets`: clean. `python3 docs/agents/check-split.py`: 0 missing.
- `bench/magpie/run.sh dev zstd9-b1048576`: 22 checks right; `... live`: 12 checks right (result files in `/tmp`, not results).
- `cargo run --release -p magpie-stress -- crash --durability disk --n 20 --tag gate-d`: pass, 20 kills, 0 of 56 accepted writes lost (`results/stress-crash-gate-d.json`; its times are of a busy machine and are no result).

### Limits

One machine (macOS, APFS), busy. No power cut was made: the flush order of a restore is noted by a test hook, not proved on a drive. The probe object of `prepare` is deleted at once, so no test sees where it comes (its place is by reading the code). `open_on` reads the record only where its span folder has one: a folder of a bucket has none, and there the two payloads are the door. The fixtures are of this build, not of a release tag: before release 1 a change of `SCHEMA_VERSION` makes them again (D255). Not measured: the time of an open with the door (it reads the record, both `meta.json` of about 24 KB each, and the names of the store folder and of `wal/`, which the open reads again after it).

## F77. Pieces, build step 3, gate 4b: the search inside a filter is built and every answer is right, but a phrase next to a trace id is still 4.7 times pieces off on `small`: THE STOP RULE OF GATE 4B IS HIT (the column opens of each call)

**Status: BUILT, TESTED, COUNTED. Not timed** (rough clocks of a very busy machine: three copies of the planted bugs, the F70 run on schema 12 and the 4b measure ran at once; a direction only). Date: 2026-12-03. Base: `main` at `e31c519`, merged (`8e296df`). Design: `docs/DESIGN-PIECES.md` "Gate 4b", version 3 (`20fc1d0`). Decisions D188 to D191 (BUILT), D192 to D194 (PROPOSED). One machine (macOS, Apple silicon, AC power).

**In plain words.** A filter level with a text and a key (a trace id, a session, a user, ...) now tests only the spans of the key's list in each segment where that list is short (1,024 documents or fewer), and every step of that work is paid from a fixed allowance of the call before it runs. Every answer stays the answer of pieces off and of the scan. But on `small` the direct path is NOT faster: each call opens the columns of the pieces of every segment it visits, and their charge (the bytes on disk / 3, a safe bound) used the whole allowance of 1,000,000 steps; with a fuel of 100,000,000 the direct path answered every segment, and a phrase next to a trace id still took 4.7 times pieces off on the count (one word 5.2, a phrase next to a user id 16.9). The fix is the one the design names for this: keep the columns of a segment from call to call (`COLS`, point 6, D192), and charge an open by a tighter bound read before it.

**What was built** (commits `32e2291` to `26cdc62`).

| Part | Where | What it does |
|---|---|---|
| The primitives and their charges (D190) | `prim.rs` | The fuel of a call (`Fuel`; a worker's `Tank` takes max(64, the charge) and spends only what it took), the cursor of a word list, and the charge of each named primitive, paid BEFORE it runs |
| Recipes in runs (D188, D191) | `fast.rs` B, D, cells | A recipe and own runs are read as packed values, reserved, never expanded; `holds` walks places (run, index) and finds the anchor hits of a run by a binary search |
| One `Ask` for a call (D191) | `fast.rs` `ask_scope`; `Store::build`, `find_traces`, `aggregate_query` | One search budget for all parts of a call (the cells of B, the work of D), the direct budget (4 MiB), the fuel, the columns and positions files opened in the call |
| The meter of D | `fast.rs` `Meter`, `DWork` | Gate 4's D: search budget, free fuel. The direct path: direct budget, every primitive paid; this crate's own compares counted against their charge (`N_OVER`) |
| `Narrow` (D188, D189) | `narrow.rs`, `Store::build` | A flat level with a text and a key; the shortest key's `doc_freq` <= T chooses the direct path (no probe); candidates by a WALK, other keys by SEEK, the range by VALUE, the parts by their own lists, W, or `holds`; the answer a sorted list; a stop drops everything, leases first, and the whole answer answers; no fuel: the later segments take the whole answer with no try |
| Hooks and counts | `testing::narrow`, `narrow_threshold`, `narrow_fuel`, `direct_budget`, `log_fuel`, `fuel_log`; `FAST_NAMES` 28 | |

**The three routes of Tantivy the design asked to check first.** (1) B, the bitpacked blocks of a term's positions: read at the head of its positions range (`Directory::open_read` of `<segment>.pos`, `CompositeFile::open`): public, and equal to ttf / 128 in T21. (2) The dictionary block of an ordinal (`get_block_with_ord`): `pub(crate)` in tantivy-sstable 0.27; TEXT is charged by the longest key of the column instead (KEYS: one stream of the dictionary), and T21 checks that no block passes 4,000 bytes and one key. (3) The rank in an optional column's index: a binary search of at most 17 steps in a sparse block, constant in a dense one: VALUE (64) covers it.

**Failed before, passes now.**

| Test | Failed on | Passes with |
|---|---|---|
| T21 `every_primitive_is_charged_its_work` (`prim.rs`) | the rule of version 2: WALK charged 30,000 for work 120,160; with WALK right, SEEK charged 1 for 128; and POSITIONS without the bit widths that one read sums again for each next block (388 for 389: `load_block`, found while the test was written) (`results/anu72-step3/gate4b/t21-v2-rule.txt`) | the charges of `prim.rs` |
| T15 `the_temporaries_are_reserved` (`tests/alloc.rs`, a counting allocator) | gate 4's code: a search with a recipe of 64 runs of 256 pieces allocated 130,592 bytes more than with 64 runs of one piece: the expansion (`results/anu72-step3/gate4b/t15-gate4-code.txt`) | runs: 210,635 against 210,603 bytes; the direct path 240,937 against 240,939 |
| T14 (one search budget for a call) | (planted bug N13, below) | one `Ask` |

**Tests.** T1: the model test asks every text query with the policy Direct (no fallback) and Whole too, against the reference; in `model_cut` the direct path answered 248 segments, tested 396 candidates (116 answers, 270 not), 98 by `holds`, and no step went over its charge (floors at about half). `tests/narrow.rs` (10): T2, T3 with T5, T4, T6, T7, T8 to T10, T11 with T12, T13, T14 with T16, T17 with T18. `tests/alloc.rs`: T15.

**Planted bugs** (`results/anu72-step3/plant-gate4b.py`, in three scratch copies at `b5579c9`; rows `"step": "gate 4b"` in `results/planted-bugs-anu72-step3.jsonl`; raw `results/anu72-step3/gate4b/plant-4b-*.json`): **23 planted, 18 caught** (N1, N3 to N11, N13, N17, N21, N23 to N27). **Not caught, 5:** N2 (a deleted candidate taken: no wrong answer is possible, every reader of an answer skips a deleted document, as G1 of gate 4); N12 (the positions of an owner not reserved: no test holds that reservation, a gap of the budget count); N22 (two words at one offset joined in the MATCH of a text with no pointer: no test asks that on the policy Direct); N28 (extra steps of `holds`: the count `N_OVER` compares all charges with the crate's own compares, too coarse); N29 (positions read before their charge: a refusal leaves no trace). Not planted, no code: N14, N15, N18 to N20 (items of point 6 not built), N16 (the owner map takes no key). V3 (fuel with no end) and V5 (`T` = `u32::MAX`) pass; V4 (`T` = 0) fails only on the counts that assert the direct path ran, no answer differs. Gate 4's E21 to E24 on the merged code: all caught (`gate4b/plant-e21-24-merged.json`); gate 4's other planted bugs were moved to the new code (`plant-gate4.py`, E4, E12, E13, E15 to E19) and NOT planted again (the stop rule came first).

**The measure** (`tests/real_search.rs` with the kinds of 4b; `results/anu72-step3/search-gate4b-<set>.json`; rough clocks of a very busy machine). On `small`, with the fuel of the code (1,000,000 steps): every answer the same, but the direct path stopped for no fuel in 144 segments of each trace-id kind (the column opens of the first segment alone pass the fuel), so the whole answer answered: 3.2 to 4.0 times pieces off on the count. With a fuel of 100,000,000 (`SEARCH_FUEL`, `/tmp` only): the direct path answered all 144 segments of each trace-id kind, every answer the same; count on / off: one word next to a trace id 5.20, a phrase of 2 to 6 words 4.70, of 10 to 20 words 2.21, a phrase of another trace 4.02, a near miss 4.69, a phrase next to a user id 16.87; the newest 50: 1.26 to 4.26. About 3.6 million steps were charged for each call, most of them the opens of the columns of the pieces (8 for each segment, charged by their bytes / 3). A profile of the loop was tried twice and caught only the making of the queries (reads of stored texts): not done.

With the fuel of the code, on 6 data sets (1092 queries; the seventh below): **0 answers differ**. The kinds next to a key:

| Kind (count on / off; [segments answered by the direct path, stopped for no fuel]) | `real-lmcache-new` | `real-wildchat` | `real-swe-smith` | `small` | `real-lmcache` | `heavy` |
|---|---|---|---|---|---|---|
| word, with the trace id of its span | 2.85 [144, 0] | 1.75 [132, 12] | 2.09 [12, 132] | 3.19 [0, 144] | 3.06 [156, 0] | 1.74 [144, 0] |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 7.05 [144, 0] | 1.09 [96, 48] | 13.27 [0, 144] | 3.96 [0, 144] | 1.21 [132, 12] | 2.28 [0, 144] |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 4.98 [144, 0] | 2.72 [48, 96] | 5.48 [0, 144] | 3.52 [12, 132] | 4.00 [124, 32] | 3.52 [0, 144] |
| phrase of 2 to 6 words over a cut, with the user id of its span | 6.08 [186, 42] | 1.46 [36, 322] | 4.41 [15, 235] | 13.46 [288, 0] | 2.40 [115, 149] | 1.05 [1, 444] |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 6.17 [144, 0] | 2.02 [96, 48] | 2.28 [0, 144] | 4.27 [0, 144] | 1.16 [144, 0] | 3.40 [0, 144] |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 9.23 [144, 0] | 1.64 [84, 60] | 5.38 [0, 144] | 5.46 [0, 144] | 10.65 [144, 0] | 4.08 [0, 144] |
| phrase of 2 to 6 words over a cut, with the hour of its span | 0.88 [0, 0] | 1.31 [0, 0] | 1.58 [0, 0] | 3.46 [0, 0] | 1.07 [0, 0] | 0.87 [0, 0] |

Where the direct path answered every segment (`real-lmcache-new`: 144 of 144 for each trace-id kind, no stop), a phrase next to a trace id was still 7.05 times pieces off on the count: the stop is not only the fuel. Where the fuel stopped it (`real-swe-smith`, `small`, `heavy`), the whole answer answered after the paid work (13.27 on `real-swe-smith`, as gate 4's 17.08 on schema 12).

`real-swe-smith-full-history` (ended after the commit of the table): 182 queries, **0 answers differ**; count on / off [direct, stopped for no fuel], in the order of the kinds of the table: 2.52 [144, 0]; 1.77 [0, 144]; 5.26 [0, 144]; 1.25 [1, 338]; 2.09 [0, 144]; 4.24 [0, 144]; 1.04 [0, 0].

**THE STOP RULE OF GATE 4B IS HIT** (D193): a phrase next to a trace id more than 1.5 times pieces off on real data (`small`: 4.70, also with a fuel that pays every step). As the brief says: stop and report. The cause, by the counts: each call opens the columns of the pieces of every segment it visits, and pays for them (a safe bound, about 1,000 times their real header work for a string column, and their real time is in the clocks too). The plan to win, on paper before code: (1) `COLS` (point 6, D192): the columns of a segment kept as a budgeted part of the reader state, so a call pays an open once for a segment, not every time; its memory reservation checked against a counting allocator first; (2) a tighter charge of a column open read before it: the value count of a single-valued column is at most `max_doc`, the blocks of a dictionary are its bytes / 4,000; (3) then the profile of the loop on a quiet machine (`SEARCH_LOOP` with `SEARCH_FUEL`), and the timed run.

**Suites.** On HEAD `26cdc62`: `cargo check --workspace --all-targets` 0 warnings; core 353 passed, 0 failed, 19 ignored (plain) and 353 passed (`pieces-default`); server 66 passed (9 S3 tests skipped: no MinIO); bench dev 22 ok, 0 wrong, plain and `PIECES=1`. On the merge (`8e296df`): Node 281 of 281, Python 27 of 27.

**What differs from the design.** (1) TEXT is charged by the longest key of the column (KEYS), not by the bytes of the block of the ordinal (route 2 is not public). (2) POSITIONS has the term m (m - 1) / 2 (T21). (3) A flat child of an `and`, an `or` or a `not` is a level of its own and is narrowed by itself (its answer is exact; no key crosses levels). (4) A stop for no fuel with the policy Direct is an error (as the design asks), and the whole answer with Adaptive. (5) `COLS`, the term infos kept, one pattern and the prune of point 6 are not built (N14, N15, N18 to N20: no code).

**Limits.** One machine, very busy: the clocks are a direction. The measure has no session ids on `small` (its spans have none), so the session kinds are empty there. Not measured: the other six data sets with a large fuel, the first query after an open or a merge, concurrent calls, S3.

**The cause, measured (2026-12-03; `results/anu72-step3/gate4b/profile/`).** A profiling loop (`tests/real_search.rs` `profile`, ignored: ONE store opened read-only, the 12 filters of one kind written by `SEARCH_DUMP` to a file outside the repo, each counted again and again in one warm process; `sample <pid> 25` once the loop runs; `profile-table.py` gives each sample of a frame's own time to the nearest frame with a category, and leaves waiting threads out). A short phrase next to a trace id; the machine was busy with other builders (load 12 to 19): proportions are a direction. The mean of one warm count, and where it goes (us of one count):

| | `real-swe-smith` off | on, fuel of the code | on, fuel 10^8 | `small` off | on, fuel of the code | on, fuel 10^8 |
|---|---|---|---|---|---|---|
| One count | 132.5 | 2,181.2 | 313.0 | 26.6 | 106.1 | 136.7 |
| Column opens (the column found by name in the columnar, its codec, its dictionary) | 11.8 | 193.9 | **156.2** | 8.9 | **55.9** | **98.0** |
| Cursors: postings and positions decode, seek, walk | 108.6 | **946.7** | 50.7 | 8.7 | 15.6 | 8.3 |
| Gate 4's whole answer (cells, B, D, ScanWeight) | 0.6 | **900.0** | 0.4 | 0.4 | 10.7 | 0.4 |
| `holds`: owner map, anchor index, places of owners | 0 | 0 | 56.7 | 0 | 0 | 6.2 |
| Word-list lookups (term infos, FST) | 2.4 | 99.3 | 12.5 | 1.8 | 3.7 | 5.6 |
| The direct path, other | 0.7 | 1.5 | 14.3 | 0.5 | 1.1 | 4.6 |
| Positions files (`CompositeFile`, the head of a range) | 0 | 0 | 9.6 | 0 | 0.9 | 5.6 |
| The allowance (Tank, Meter, Fuel) | 0 | 0.1 | 4.7 | 0 | 0.1 | 0.7 |
| Tantivy's query machinery, building the query, the loop, other | 8.5 | 22.9 | 7.6 | 6.2 | 18.1 | 7.0 |

The cause is the column opens of each query, twice: their time (each query opens the 8 columns of the pieces of every segment it visits; 156 of 313 us on `real-swe-smith`, 98 of 137 on `small`, against 12 and 9 for the columns that pieces off opens), and their charge (bytes / 3: with the fuel of the code the direct path stops at its first segment, and gate 4's whole answer runs after it: 2,181 us). A first table gave 8 us of pieces off to "the trace id text"; the frames were Tantivy's look-up of a column by name in the columnar's directory (`ColumnarReader::read_columns`, a stream of an sstable): a column open, as the table above counts it. The design of the remedy is on paper (`docs/DESIGN-PIECES.md` "Gate 4b, the next step", D195 to D197, PROPOSED): keep the columns of a segment across queries (`COLS`), charged once, with a tighter charge of an open.

**The five planted bugs that passed, now with tests** (planted again at `5185f29`, `741337d` and `3b71904`; rows `"step": "gate 4b, again"`; raw `results/anu72-step3/gate4b/replant-*.json`: **all five caught**, so gate 4b is 23 planted, 23 caught):
- N2 (a deleted candidate tested): it cannot change an answer, because every reader of a scorer skips a deleted document: Tantivy's `collect_segment` (`collector/mod.rs`: `for_each` and `for_each_no_score` with `alive_bitset.is_alive`), `count` (`NarrowWeight::count` counts with the alive bits), `export.rs` (the alive bits) and `store.rs` `each_live` (`is_deleted`); no other code of the crate reads a scorer of a built query. So it is an equivalent mutant for the answers; it is now caught as a rule of work: `k_t_and_a_time_range` checks that the direct path tests the 8 live candidates of a list that holds 8 deleted ones too.
- N12 (the places of a word in an owner not reserved): `the_places_of_a_word_in_an_owner_are_reserved` (`tests/fast.rs`): an owner whose piece has `zz` 40,000 times (160 KB of places); while D holds its work, every part reserved at least what it allocated; the hold goes before the checks. Missed twice before: 12 KB of places under about 66 KB of slack of the other reservations, then a failed check that left the held search waiting (a hang).
- N22 (two words at one offset joined, a text with no pointer): T4 now has short texts with no pointer, in the segments of the texts with pointers, on the policy Direct; one of them has both forms of the escaped word but `refund` at another place (`see nrefund policy here refund`). Missed twice before: the short texts alone in a segment with no recipe (no direct path), and texts without the second word, which the cursors of every word refuse before MATCH.
- N28 (extra steps of `holds`): each own loop now checks its compares against its OWN charge at once (`Meter::within`: the search of a run and of the places of a word in `holds`, `piece_of`, the sorts, each text of the anchor index, MATCH), and `N_OVER` counts each excess (0 in `model_cut`). Missed once before: a check of the sums, where the generous charge of a sort hid the extra steps.
- N29 (positions read before their charge): the fuel counts each read of Tantivy AT the read (`testing::fuel_reads`); T13 sweeps the fuel from 200 to 40,000 steps (100 values, more than 20 stops) and checks at each that the reads of the call are at most its paid OPEN and POSITIONS.

**D195 and D196 built (2026-12-03; commits `2169a35` to `e08dd11`): the warm stop rule HOLDS.** The 7 numeric columns of the pieces (`p`, `o`, `r` of both text fields, `started_at`) and the positions files of a segment are parts of the reader state, kept by segment id, made through one path (`fast.rs` `cols_of`, `pos_blocks`: the reader state's `part`, one builder). Before an open, the preflight (`look_column`) reads the tail and headers of the column through `file_slice` (no open), keeps its handle, and from `num_rows` and `num_docs` charges and reserves the open. `trace_id` is not kept. The check of a recipe peeks at the cache. The prune runs for each query. The design is DESIGN-PIECES "Gate 4b, the next step", version 2.

*The warm loop again* (the same 12 filters of a short phrase next to a trace id, the same harness; a machine shared with other builders, load about 5: a direction). One count, us:

| | `real-swe-smith` off | on, fuel of the code | on, fuel 10^8 | `small` off | on, fuel of the code | on, fuel 10^8 |
|---|---|---|---|---|---|---|
| Before D195 (the table above) | 132.5 | 2,181.2 | 313.0 | 26.6 | 106.1 | 136.7 |
| **After D195** | **95.0** | **106.5 (1.12 times)** | 104.0 | **21.3** | **21.0 (0.99 times)** | 20.7 |

Where the time of a warm count goes now, before -> after (us; `results/anu72-step3/gate4b/profile-d195/`): on `real-swe-smith` with pieces on, column opens 193.9 -> 5.7, gate 4's whole answer 900.0 -> 0.4 (the direct path answers: no fuel stop), cursors 946.7 -> 35.9, `holds` 0 -> 41.3 (now the largest part), the direct path 1.5 -> 8.0, word lists 99.3 -> 6.8, the allowance 0.1 -> 3.2; on `small`, column opens 55.9 -> 0.8, cursors 15.6 -> 6.3, `holds` 0 -> 4.3. The two runs of pieces off moved too (132.5 -> 95.0, 26.6 -> 21.3): the machine was less busy; the ratios are within one run.

*Cold: the first pass after an open* (the 12 filters once, in a fresh process; 3 processes each; the first process of each also read the files from disk, about 3 ms a query, left out; `cold-first-pass.txt`): `real-swe-smith` off 170 to 175 us a query, on 159.5 to 159.9 (28 column opens: 7 for each of 4 segments, 1 positions file, the direct path in all 12, no fuel stop); `small` off about 56, on 73 to 85 (21 column opens, 3 positions files): about 1.4 times. Not measured: the first query after a merge, after an eviction, and several calls at once (the tests prove their answers, not their times).

*Tests that failed before and pass now.* `the_columns_of_a_segment_are_kept`: a warm query opened 64 columns and 4 positions files on the code before (`d195-before.txt`); now 0, also after a delete-only commit and, once warm again, after a merge. T22 (`tests/alloc_cols.rs`, a counting allocator): the preflight of every column allocates at most its reservation (8 KiB), and its open at most its estimate, for full, optional and multi-valued columns, both codecs, 511 to 513 rows, more values than documents, sparse recipes at high document numbers, and a blockwise-linear column of about 100 blocks (an open of 9,152 bytes against an estimate of 13,568). The snapshot tests: four cold calls at once open what one opens; a read-only store refreshed finds the parts of its unchanged segments; an old query held across a merge answers for its own commit and makes the part of its second segment late, and the next keyed queries sweep the parts of the gone segments; segments with an input only and an output only. `two_searches_under_one_budget` now gives the kept parts their room (6,000 bytes more than they reserve).

*Planted bugs* (rows `"gate 4b, D195"` and `"gate 4, after D195"` in the planted-bug record): N30 to N35 all caught: N30 (the preflight opens the column) and N31 (blocks from the compressed bytes) passed the first T22 and are caught since it has a large column; N32 (the pinned columns of another segment) is caught by a hang (a narrow test waited 25 minutes) and by wrong answers of `model_cut` and of 8 tests of `tests/fast.rs` (*corrected 2026-12-03, review A:* the text said "only by a hang"; `gate4b/plant-n30-a.json`); N33 (no prune in the direct path), N34 (a missing positions slice of an unused field as damage), N35 (the recipe check builds the kept columns) by the narrow tests. V3 and V5 pass. N15, N19, N20 have their code elsewhere (the prune for each query; the key (segment id, kind) of gate 4; G11). Gate 4's 45 again on this code: 38 planted, 38 caught, 5 with no code (G1, G2, E25, E26, E27), V1 and V2 pass (*corrected 2026-12-03, review B, finding 4:* the text said 7 with no code; the two variants have code and passing runs).

*Suites* at `e08dd11`: core 359 passed, 0 failed (plain); with `pieces-default` 358 passed and 1 failed: `old_scores_stay_valid` ("another writer has this store open"), then 5 of 5 runs of `tests/scores.rs` with `pieces-default` passed: the race of a test that starts a child process while another test of its file holds a store (`crates/core/AGENTS.md`, Tests; `tests/scores.rs` starts children in its crash tests and has not the guard of `tests/references.rs`), in a file this change does not touch; for ANU-81. Server 66 passed; bench dev 22 ok, 0 wrong, plain and `PIECES=1`.

**THE STOP RULE OF D197 HOLDS (warm):** a short phrase next to a trace id is 1.12 times pieces off on `real-swe-smith` and 0.99 times on `small`, warm, every answer the same. D197 is a warm experiment: it does not accept gate 4b (D193's seven data sets and kinds stand), and pieces stay off by default. Next: the measure of F77 on the seven data sets with this code, the first query after a merge, and, on `real-swe-smith`, `holds` (41 us: now the largest part) split by its steps before any other cache.

**The full measure after D195 (2026-12-03): every answer the same on the seven data sets, but D193's targets are missed where the list of the key is long** (a user, or an agent trace of about 1,000 spans). 1,862 queries, 0 answers differ.

*How.* `tests/real_search.rs` `search` with 27 kinds: the 9 of F70 with no filter, the 10 of 4b next to a key or an hour, and 8 more (one word and a long phrase next to a user id and next to the hour; `contains` of one word next to a trace id, a user id, a session id, the hour); 12 queries of each kind (2 for `contains` of several words), each the count, the newest 50 and the count on 4 threads, median of 3, pieces on against off, in one process. The stores were loaded again by the bench of `8b70dda` and searched by the test of `8b70dda`: the search code is the same in the merge `e113744`, but the merged code has the door and refuses a store with no `store.json`. Three sets ran at once, next to the suites and the tests of other sessions (load 11 to 17): every time is a direction only. No data set has a session id on a span found in 20,000 tries: the four session-key kinds had 0 queries on every data set (*corrected 2026-12-03, review A:* the text said five), so there is no session-key result on real data. Raw: `results/anu72-step3/search-gate4b-full-<set>.json` (each query: its kind, its word count, its count of spans, same or not, its times, its counts; no text); the tables: `results/anu72-step3/gate4b/full-table.py`.

| Data set | spans | segments | queries | answers not the same | kinds over 1.5 (count) | count on / off, all kinds but gate 5 (geometric mean) | newest 50 | count on 4 threads |
|---|---|---|---|---|---|---|---|---|
| `small` | 809,982 | 3 | 266 | 0 | 10 of 22 | 1.51 | 1.27 | 1.48 |
| `heavy` | 126,502 | 15 | 266 | 0 | 5 of 22 | 1.20 | 1.26 | 1.34 |
| `real-wildchat` | 454,445 | 7 | 266 | 0 | 6 of 22 | 1.09 | 1.23 | 1.34 |
| `real-swe-smith` | 341,370 | 4 | 266 | 0 | 8 of 22 | 1.48 | 1.16 | 1.31 |
| `real-swe-smith-full-history` | 341,370 | 22 | 266 | 0 | 3 of 22 | 0.81 | 1.30 | 1.28 |
| `real-lmcache` | 48,034 | 11 | 266 | 0 | 3 of 22 | 0.75 | 0.77 | 0.76 |
| `real-lmcache-new` | 48,034 | 3 | 266 | 0 | 10 of 22 | 1.47 | 1.31 | 1.41 |

| Kind (count on / off [direct segments, stopped for no fuel]) | `small` | `heavy` | `real-wildchat` | `real-swe-smith` | `real-swe-smith-full-history` | `real-lmcache` | `real-lmcache-new` |
|---|---|---|---|---|---|---|---|
| word | 2.98 | 1.20 | 2.69 | 3.01 | 2.57 | 2.06 | 2.21 |
| phrase of 2 to 4 words inside a piece | 1.21 | 0.48 | 1.49 | 1.09 | 0.40 | 0.77 | 2.01 |
| phrase of 2 to 6 words over a cut | 2.10 | 1.04 | 1.86 | 0.98 | 0.49 | 0.74 | 1.49 |
| phrase of 10 to 20 words inside a piece | 0.82 | 1.55 | 2.43 | 1.87 | 0.35 | 1.71 | 0.81 |
| phrase of 10 to 20 words over a cut | 2.40 | 1.49 | 1.63 | 4.87 | 3.28 | 0.21 | 2.27 |
| phrase over two cuts (a whole piece and words on both sides) | 1.57 | 1.11 | 1.43 | 0.88 | 0.05 | 0.03 | 1.09 |
| contains of one word | 1.09 | 0.99 | 0.83 | 0.94 | 0.73 | 0.95 | 0.88 |
| prefix of one word | 1.55 | 1.44 | 2.40 | 1.23 | 1.43 | 1.25 | 1.59 |
| contains of several words (gate 5: the scan) | 429.62 | 591.36 | 12.49 | 139.61 | 428.83 | 301.11 | 48.74 |
| word, with the trace id of its span | 0.48 [144, 0] | 0.62 [144, 0] | 0.32 [144, 0] | 0.49 [144, 0] | 0.25 [144, 0] | 0.35 [156, 0] | 0.49 [144, 0] |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 0.76 [144, 0] | 1.31 [144, 0] | 0.32 [144, 0] | 0.99 [144, 0] | 0.80 [144, 0] | 0.32 [144, 0] | 2.57 [144, 0] |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 1.08 [144, 0] | 1.29 [144, 0] | 0.84 [144, 0] | 2.64 [144, 0] | 1.39 [144, 0] | 1.48 [156, 0] | 1.70 [144, 0] |
| phrase of 2 to 6 words over a cut, with the hour of its span | 1.66 | 1.31 | 1.19 | 1.15 | 0.72 | 0.86 | 1.15 |
| phrase of 2 to 6 words over a cut, with the session id of its span | none | none | none | none | none | none | none |
| phrase of 2 to 6 words over a cut, with the user id of its span | 14.03 [288, 0] | 1.93 [799, 169] | 1.21 [186, 258] | 6.29 [136, 134] | 1.15 [458, 439] | 1.41 [280, 12] | 4.53 [215, 13] |
| word, with the session id of its span | none | none | none | none | none | none | none |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 0.39 [144, 0] | 0.70 [144, 0] | 0.63 [144, 0] | 0.38 [144, 0] | 0.86 [144, 0] | 0.43 [144, 0] | 2.53 [144, 0] |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 1.02 [144, 0] | 1.58 [144, 0] | 0.49 [144, 0] | 2.08 [144, 0] | 1.01 [144, 0] | 2.06 [144, 0] | 3.37 [144, 0] |
| phrase of 10 to 20 words over a cut, with the session id of its span | none | none | none | none | none | none | none |
| word, with the user id of its span | 2.64 [288, 0] | 0.78 [936, 0] | 0.91 [992, 0] | 0.86 [396, 0] | 0.48 [1068, 0] | 0.98 [264, 0] | 0.91 [264, 0] |
| word, with the hour of its span | 1.21 | 1.03 | 1.54 | 1.13 | 1.21 | 1.12 | 0.65 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 8.36 [288, 0] | 3.35 [610, 242] | 1.46 [198, 226] | 9.83 [138, 141] | 2.72 [458, 409] | 1.35 [272, 12] | 4.54 [216, 12] |
| phrase of 10 to 20 words over a cut, with the hour of its span | 1.55 | 2.44 | 0.99 | 3.17 | 1.25 | 0.35 | 1.11 |
| contains of one word, with the trace id of its span | 1.17 | 1.16 | 1.07 | 1.03 | 1.06 | 1.17 | 1.08 |
| contains of one word, with the user id of its span | 1.10 | 1.03 | 0.97 | 0.83 | 0.89 | 1.16 | 0.93 |
| contains of one word, with the session id of its span | none | none | none | none | none | none | none |
| contains of one word, with the hour of its span | 1.12 | 1.03 | 1.01 | 0.98 | 0.92 | 1.05 | 0.97 |

*Against D193's targets* (a direction: the targets are for a quiet machine). Under the targets: one word next to a trace id (0.25 to 0.62), one word next to a user id (at most 2.64), the hour kind, `contains` of one word with any key (0.83 to 1.17), and a phrase next to a trace id on `small`, `heavy`, `real-wildchat` and `real-lmcache` (at most 1.48). Over the targets: a phrase next to a user id (2 to 6 words: 14.03 on `small`, 6.29 on `real-swe-smith`, 4.53 on `real-lmcache-new`; 10 to 20 words: 8.36, 9.83, 4.54, and 3.35 on `heavy`), a phrase next to a trace id on `real-lmcache-new` (2.57 and 1.70; the near miss 3.37, the miss 2.53) and a long one on `real-swe-smith` (2.64), and with no filter on `real-swe-smith` a long phrase over a cut (4.87) and one word (3.01). A long phrase next to the hour (a new kind) is up to 3.17 (`real-swe-smith`). On `real-swe-smith-full-history` every kind next to a trace id is at most 1.39 and a phrase next to a user id 1.15 and 2.72; with no filter one word is 2.57 and a long phrase over a cut 3.28 (that kind on the full history is out of 4b by name, D193). **So the stop rule of D193 stays hit** (a direction; D197's warm rule for one kind still holds).

*The cause, by the counts.* Where a kind misses, the direct path tests many candidates: a phrase next to a user id 978 to 4,240 candidates a query, next to a trace id on `real-lmcache-new` and `real-swe-smith` 809 to 1,040 (on `small` 124 to 126, on `real-wildchat` 73 to 91), each with a pointer tested by `holds`. The direct path walks the key's list whenever that list has 1,024 documents or fewer in a segment (`T`), however common or rare the words are; pieces off joins the lists of the words and of the key, which the rarest word drives. Where the fuel stopped the direct path (a user id on `heavy`, `real-wildchat`, `real-swe-smith`: 134 to 258 segments), the whole answer ran after the paid work. *The plan to win* (on paper first, not built): (1) choose the start of the direct path by its cost in the segment: the shorter of the key's list and the rarest word's lists (own and W), each tested against the other by SEEK, instead of a fixed `T`; (2) keep the places of a word in an owner across calls (the split of `holds` below: 51.9 of 79.7 us); (3) find the cost of four calls at once by a profile of four threads (below). Then the full measure again, and the timed run on a quiet machine.

*Cold, and four calls at once* (`tests/real_search.rs` `cold`, on fresh copies of the stores, the 12 filters of a short phrase next to a trace id, 3 runs; raw `gate4b/cold-<set>-run<k>.json`, table `gate4b/cold-table.py`). The merge is `purge_deleted` after a delete of the trace of the first filter on both stores: one span segment new in each run. The first version of this test took a close and an open for a merge; its segment ids did not change (`close` does not merge), so it measured an open, and the test was changed before these runs.

| us of a query, median of 3 runs (on / off) | `small` on | off | on / off | `real-swe-smith` on | off | on / off |
|---|---|---|---|---|---|---|
| warm | 30.8 | 30.8 | 1.00 | 128.6 | 150.3 | 0.86 |
| first pass after a commit and a read-only refresh | 75.4 | 45.0 | 1.67 | 256.4 | 142.5 | 1.80 |
| four calls at once (wall time / all counts) | 35.9 | 20.4 | 1.77 | 119.0 | 52.8 | 2.25 |
| first pass after a merge (`purge_deleted`) | 109.0 | 71.9 | 1.52 | 6435.4 | 6952.6 | 0.93 |
| then warm, after the merge | 45.5 | 49.7 | 0.92 | 130.0 | 162.7 | 0.80 |
| first pass after a close and a read-only open | 155.8 | 112.6 | 1.38 | 199.9 | 188.4 | 1.06 |

Span segments before the merge, after it, and new: 4, 4, 1 on `small` and 5, 5, 1 on `real-swe-smith`, in each run. Every answer the same in the 3 runs. The first pass after a refresh and four calls at once are slower with pieces on (1.67 to 2.25 times) where one call alone is not (1.00, 0.86). For the refresh, the new segment's parts are made in that pass. For four calls the cause is not measured; the parts they share are the one lock of the reader state's cache (each look-up of a kept part takes it) and the shared atomic counts. After the merge both sides take 6 to 7 ms a query on `real-swe-smith` in the first pass (the files of the new segment; not split further), then warm again.

*`holds` split by its steps* (`results/anu72-step3/gate4b/holds-split.py` on the call graphs of the warm loop after D195, the samples of the table "After D195" above; `profile-d195/holds-split-<set>-on.txt`; a direction). That table gave `holds` 41.3 us of a count on `real-swe-smith`: only the code of `holds` and its maps, because each sample went to the NEAREST category, and the seeks, the cursor opens and the column reads that `holds` calls were counted as cursors and columns. Under the frames of `holds` there are 79.7 of 106.5 us on `real-swe-smith` and 9.9 of 21.0 on `small`. Each sample of a frame's own time goes to the nearest step above it (us of one count):

| Step of `holds` (and inside it) | `real-swe-smith` | `small` |
|---|---|---|
| **The places of a word in an owner** (`places`: the positions of the word in the text of the owning span, kept for the call) | **51.9** | **6.7** |
| ... seek a cursor to the owner (`Cursor::seek`) | 16.5 | 1.7 |
| ... its own code | 14.0 | 1.5 |
| ... open a cursor (LOOK, the head of positions, OPEN) | 11.1 | 2.0 |
| ... hash maps (the memos of places, pieces, cursors) | 6.6 | 1.0 |
| ... the positions (`Cursor::positions`), allocation, the allowance | 1.6, 1.5, 0.6 | 0.2, 0.3, 0.1 |
| **The walk of `holds` itself** (runs, hits, binary searches) | **14.5** | **1.8** |
| ... its own code; column reads; the allowance; allocation | 10.3; 1.3; 1.1; 1.0 | 1.0; 0.1; 0.1; 0.1 (and 0.3 cursor opens) |
| **The ends of a piece of an owner** (`piece_at`: VALUES of `o`) | **11.6** | **1.2** |
| ... its own code; hash maps; allocation; column reads | 7.3; 2.7; 0.9; 0.6 | 0.7; 0.3; 0.1; 0.1 |
| The owner of a piece (`piece_of`: a binary search in the map) | 1.4 | 0.1 |
| The anchor index (made once for each trace and hour of a call) | 0.2 | 0.0 |
| The owner map (made once for each trace and hour of a call) | 0.1 | 0.0 |

So on `real-swe-smith` two thirds of `holds` are the places of a word in an owner, and of those more than half are the cursor of the word: its open (11.1; once for each segment, field and word of a call, and again when an owner comes before its place) and its seeks to the owners (16.5). The owner map and the anchor index cost almost nothing (each made once for a trace and hour of a call). No new cache is built. The candidate by these numbers: the places of a word in an owner kept across calls, as a part of the reader state (they depend only on the segment, the owner, the field and the word, so a segment id keys them as it keys `COLS`); a warm query would then skip the open, the seeks and the read of the positions (an expectation, not measured).

*The race of `tests/scores.rs`.* The guard of `tests/references.rs` is in `tests/scores.rs` (`CHILDREN`, `together`; test-only): a crash test starts its child while no other test of the file runs. Then 20 of 20 runs of `tests/scores.rs` with `pieces-default` passed (`gate4b/scores-guard-20-runs.txt`). Twenty passes do not prove the race gone; the guard takes away its cause, as in `tests/references.rs` (0 of 120 after).

*Suites on the merge* `e113744` (main `36b4888` merged: gates D and F, gate 3c, the viewer): core 382 passed, 0 failed (plain) and 382 passed, 0 failed (`pieces-default`); server 76 passed (the S3 tests skipped: no MinIO); bench dev 22 ok, 0 wrong, plain and `PIECES=1`; Node 281 of 281; Python 27 of 27; `check-split.py` exit 0.

*A note (2026-12-03): the remedy is on paper, not built.* `docs/DESIGN-PIECES.md` "Gate 4c" (D300 to D307, PROPOSED, not reviewed): start the direct path from the shorter of the key's list and the rarest word's four lists (own and W, input and output: `doc_freq` from four LOOKs, paid from the fuel); check that each word of a phrase is in the candidate's own or W list before `holds` (a necessary condition by I2); keep the `trace_id` column once its open is proven (sstable version 3 keeps its index as slices of the file); one memo of `holds` for the whole call, not one for each segment; a word's places kept across queries only if two conditions hold; four calls at once profiled first (every growth of a reservation takes the one lock of the reader state's cache). Its stop rule: a phrase next to a user id at most 3 times pieces off, next to a trace id at most 1.5, any kind at most 3, 0 answers differ. Kinds with no key over 3 in this measure (a long phrase over a cut 4.87 and one word 3.01 on `real-swe-smith`, a long phrase next to the hour 3.17) are not changed by 4c (D307). In the text of gate 4b, "4c" (D194: a trace id pushed into the span joins) is now called 4d.

*Decision (Anurag, 2026-12-03; D308):* the rule "every kind at most 3 times" stays in gate 4c's stop rule. The three kinds with no key over 3 times in this measure (direction only: a long phrase over a cut 4.87 and one word 3.01 on `real-swe-smith`, a long phrase next to the hour 3.17) are timed on a quiet machine first; those confirmed over 3 get their own design, gate 4e, on paper later.

**The fixes of the two reviews (2026-12-03; D198, D199).** Codex reviewed `b22bf10..9df2fe7` in two parts (answers: `~/magpie-reviews/magpie-g4-review-a.md`; memory, caches, claims: `-b.md`); both said "do not merge". Each fix-now finding was first reproduced by a test that failed on the code before the fix (`results/anu72-step3/review-g4/<finding>-before.txt` and `-after.txt`):

| Finding | The test | Before the fix | After |
|---|---|---|---|
| A1 (P1): the anchor index of a trace hour keyed by (trace, hour) only; one work serves both text fields, and each chooses its own anchor | `tests/anchors.rs`: two spans of one trace with the same texts (ordinary writes), the input has `alpha` and not `beta`, the output both or neither; the phrase `alpha beta` with the trace id, every way of asking against pieces off | 24 mismatches: counts 1 for 2 and 1 for 0 on Adaptive and Direct, the newest rows, pages and cursors, a session key, `not`, `or`, `find_traces`, and **a delete by a trace filter that deleted 1 trace and 2 spans where pieces off deletes nothing** | 0 mismatches (Adaptive, Direct with no fallback, Whole, the scan) |
| B1 (P1): positions, match starts and cursors of the direct path and of gate 4's matcher read with no reservation; the answer list not counted while its scorer lives | `tests/budget.rs` (the reviewer's case: a store written with pieces off, then one commit with a chat and `alpha beta` x 10,000 of an old trace): a direct budget of 16 KiB, a search budget of 16 KiB, the answer list held, and one word with a direct budget of 1 KiB | no stop for room, no fall back to the scan, 74,792 bytes held = 74,792 after | each stops or falls back with the answer of pieces off; the list counted while held (*corrected 2026-12-04, the re-review:* not every buffer: `Lists` and five smaller buffers were still made with no reservation; see below) |
| B2 (P1): a request count read, then added in a second step | the unit test of `fast::admit` and `tests/admission.rs` (two workers of one call held by a test hook between the read and the change; a direct budget of 100 bytes, each first admission 64; *since 2026-12-04:* the first admission is the list of keys, 768 bytes, and the budget 1,000) | both pass: the count reached 128 | one passes; the count at most 100 |
| B3 (P1): KEYS charged by the compressed bytes and walking every entry; TEXT under a block; reads of the column directory, of offsets and of a positions head before their charge; the open of a column charged 1 step a block | `tests/fuel.rs` (20,000 similar trace ids and a chat of a user; the work counted from the dictionary by its delta format) and a fuel sweep; T21's new cases | KEYS 1,873 steps for 20,001 entries and 240,004 key bytes; TEXT 4,076 for a block of work 8,024; 299 reads before a charge; a blockwise open of work 300 charged 123 | BLOCKS (the block headers) replaces KEYS; every charge at least its work; no read before its charge in that sweep (*corrected 2026-12-04, the re-review:* the sweep is warm; the check of the recipes on a cold segment still read before any charge; see below) |
| B4 (P2): F77 said 7 rows with no code | recounted from `plant-gate4-again-*.json` | 7 | 5 (G1, G2, E25, E26, E27), corrected in place |

*Where else is per-word or per-field work keyed by less than its identity?* Read for A1, each memo of gates 4 and 4b: the owner map (trace, hour: it holds both fields and no word), the piece ends (segment, document, field), the places and cursors of `holds` (segment, document or field, the word's index inside the work of one part), `Lists` (one for each field), the cells (segment, field, inside one part), the parts of the reader state (segment id, kind; the bits of `BITS` are a function of the segment), the call's pins (segment id), the scan's resolver (a piece number, unique in a store: one counter). None keys by less than what it holds; the anchor index was the only one. `tests/anchors.rs` covers the field and anchor case; D303 of gate 4c (a memo for the whole call) must key the same way.

*The proof made stronger (review A, finding 4; a helper's commits `8f4332b`, `d6ba28c`, `012b8fd`, merged).* `model_cut`: each seam, long and three-piece needle is also asked next to each key of its span (trace id, session id, user id), as a count and a list of 100, on Adaptive, the scan, Direct (no fallback) and Whole, from inputs and from outputs, and with phrases from an output that the span's input does not hold in a span whose both texts point (new floors: 1,108 needles from inputs, 1,226 from outputs, 28 of the last kind, on the code with A1 fixed). On the code before the fix of A1 these keyed needles gave 8 wrong answers (`model_cut` seeds 5003, 5006, 5012, 5013; `model_json` 6004, 6006, 6014; `model_rebuild` 7014), all of the A1 class (they go away when the anchor index is cleared between the fields). T7 (`tests/narrow.rs`) now has copies that differ inside the compared previews, a real merge (`purge_deleted`, every span segment id new) between pages 1 and 2 and a read-only follower's refresh between pages 2 and 3, a keyed phrase over pieces (the direct path ran, by its counts), and compares ids, previews, whole texts and cursors with pieces off. `tests/real_search.rs` "same" also compares every field of the newest 50 rows (60-character previews and whole texts, in memory only) and walks pages of 20 rows to the end (at most 50 pages), comparing each page and its cursor. *A cost found by it:* with A1 fixed, three needles of phrases over two cuts stop the direct path for room on Direct with the 4 MiB of the code (each field keeps its own anchor index, and B1 reserves more); Adaptive falls back to the right answer; T1's Direct run now has 64 MiB (it checks answers; the budgets have their own tests), and the full measure counts the stops for room.

*Planted again* (after Anurag's rule of 2026-12-03 that the laptop must not get slow: one campaign at a time, low priority, two test threads; rows `"gate 4b, after the review fixes"`, `"gate 4, after the review fixes"`, `"review g4"`, `"review g4, the tests made stronger"` in `results/planted-bugs-anu72-step3.jsonl`; raw `review-g4/replant-*.json`). The planted bugs of gates 4 and 4b whose code is in a function that these fixes changed: gate 4b N1, N2, N5 to N7, N11, N21, N22, N26, N28, N31 (its edit moved to the new charge): 11 planted, 11 caught; gate 4 G13, E4, E9, E11 to E15, E17 to E19: 11 planted, 11 caught, V1 and V2 pass. (Five more sit in functions named `new` that these fixes did not change: not planted again.) The review's own findings planted again, each the reverse of its fix (`plant-review-g4.py`, R1 to R12): at first 9 caught and 3 NOT CAUGHT: R3 and R4 (positions read with no room asked: the match starts alone already passed the 16 KiB of `tests/budget.rs`) and R12 (the text of a trace id with no room asked: the owner maps of the same call reserve more than the texts); and R2 was caught by the unit test only (the hook kept the value the admission computed, not the count). The tests were made stronger (the smallest budget with which each path answers must cover its cursors and positions; the hook keeps the real count; the fuel log notes each reservation, and after BLOCKS and after each TEXT a reservation of at least the largest block must follow), and R2, R3, R4 and R12 planted again: all caught (R2 now by `tests/admission.rs` too). So 12 of 12 caught; V6 (a cursor reserves 8 KiB) passes. A baseline of the runner also caught a fault of the new log: T13 summed the log as steps, and the reservations are bytes (`fuel_log` stays the charges; `fuel_log_all` has both).

*Left as limits, in ANU-81 (the later items of both reviews):* (A2) the text conditions go last in a level (D181) for every store, so a key that is not in a segment hides the expansion error of a later `contains` of several words (`trace_id = absent AND contains("a a")` gives 0 where main's order gives the error): an error-policy change, not a wrong match; (A3) D171's forced collision (a test hook) is an exception to "every path answers as the scan": the fast word path trusts the words of W, the scan rebuilds the owner's bytes; (review A) the planted bugs N30, N31, N33 to N35, N2 and V4 are caught by allocator, work or counter checks, not by wrong answers; (review B) a cell under construction has no unwind guard (a panic of its builder could leave a waiter); the prune of the reader state runs from text queries only; the memory of many stores and many calls at once (100 tenants x 64 MiB = 6.25 GiB of charged allowance, by arithmetic), S3 and cancelled calls are not measured.

**The re-review of `66a4ba7` (2026-12-04; D198 and D199 corrected).** Codex re-reviewed the fixes (`/tmp/magpie-rereview-gate4.md`, not in the repo): A1 fixed, B2 and B4 sound, A4 stronger; two MAJOR left, both proved by the reviewer and again here by a test that failed first (`results/anu72-step3/rereview-g4/major1-before.txt`, `major2-before.txt`):

| Finding | The test | Before the fix | After |
|---|---|---|---|
| MAJOR 1 (B1 not complete): `Lists::new` made two arrays of cursor slots and the places for each different word of a phrase with no reservation, before the reservation of a cursor; and five smaller buffers: the list of keys, the trace-key text, the word tuples of the phrase (made again for each candidate), the anchor's frequencies, a copy of the trace id in `holds` | `tests/alloc_direct.rs`: a counting allocator counts the bytes that the direct path's thread holds (`testing::IN_DIRECT`) against the reservations granted in that call (the `Room` notes); the re-review's store (a seed with pieces off, then a chat that points and a short span of the old trace); phrases of 20 absent words (direct budget 1 KiB) and 3,000 (the default 4 MiB), Adaptive and Direct; a sweep of the direct budget (1 to 60,000 bytes, every 211) over three keyed phrases | 572 cases over the grant: 20 words held 76,414 bytes for 85 granted; 3,000 words held 11,305,054 (the largest allocation 5,616,000) for 85 granted | 0 cases: each buffer is reserved before it is made; slots that do not fit are a stop, and Adaptive answers as pieces off |
| MAJOR 2 (B3 not complete): the check "a segment has a recipe" on a cold segment found and opened the recipe column before any charge | `tests/cold_reads.rs`: the store opened again for each measure through a Directory that counts reads of the span folder's `.fast` files; fuel 1 on Direct (no fallback); then a fuel sweep (1 to 3,926, every 157, and the default; since the re-check of `a0d253e` also 16,351, 16,352, 40,000 and 100,000, at and above one DIRECTORY charge) on Direct (no `.fast` read with no DIRECTORY charge) and on Adaptive (the answer of pieces off) | fuel 1: 2 reads, 1,308 bytes, nothing charged; 53 cases | 0 cases: DIRECTORY is paid first, then only the column's header is read (its count of values); the column is not opened |

*What these tests do not cover.* The buffers made on a cold segment (Tantivy's readers of a field, the kept columns and positions files in the reader state's budget, the tables of the reader state's cache and of the call's pins) are outside the direct grant: `tests/alloc_direct.rs` warms its queries first. After a stop of the direct path, the whole answer reads `.fast` files with no meter, by design (free work). *A cost of MAJOR 2's fix, found by the suites and fixed:* the check costs 16,352 steps for each field of a segment, and with nothing kept a segment with no recipe paid it on every call: about 30 such segments used the fuel of a call (1,000,000). `model_rebuild` seed 7022 (many small segments) then failed on Direct (no fallback; Adaptive falls back with the right answer); with unlimited fuel it passed. A segment never changes, so the reader state now keeps the answer for each segment and field (bookkeeping, not in the budget: pruned with the parts, emptied at 4,096 entries), and the check is paid once. `tests/cold_reads.rs` `the_check_of_the_recipes_is_paid_once_for_a_segment` (three segments with no recipe, one with): DIRECTORY charges of three calls `[14, 6, 6]` before (`rereview-g4/recipes-once-before.txt`), the later calls 0 after; seed 7022 passes with the default fuel. A store with no pieces fills this memo too (2 entries a segment); it is not a part of the reader state's budget. `tests/admission.rs` changed with MAJOR 1: the first admission of a worker is now its list of keys (room for 16, 768 bytes), so the race is set on it (a limit of 1,000).

*Planted again* (one campaign at a time, low priority, two test threads; `results/anu72-step3/plant-rereview-g4.py` in a scratch copy; raw `rereview-g4/replant-1.json` to `-3.json`; rows `"re-review g4"`, `"re-review g4, the test made stronger"` and `"re-review g4, a long trace id in the test"` in `results/planted-bugs-anu72-step3.jsonl`). The first campaign planted each fix of the re-review back (Q1 to Q9) and the earlier plants whose code or tests changed (R2, R3, R6, R12): 10 caught, **5 NOT CAUGHT**: R6 (a cursor of `Lists` with no reservation) and Q3 to Q6 (the trace-key text, the requirements of the phrase, the anchor's frequencies, the key of `holds`); V6 and V7 pass. Why: a cursor is reserved 4,096 bytes, and its open allocates about 32 on a local store (Tantivy's `OwnedBytes::empty()` for a list with no skip data), so one cursor's room hid every buffer under 4 KiB. `tests/alloc_direct.rs` now counts the cursors' heap apart (what a list's open allocates, against the `RoomCursor` notes; the rest against `Room`) and needs one cursor reservation for each list opened. On the fixed code that stricter test failed three ways, each fixed: a word's term (a buffer) was made for each look-up of its list (8,427 bytes held for 8,421 granted; now looked up by its bytes, as `get_term_info` does); the owner map's walk opened a list with no cursor reserved (5 lists opened, 4 reserved); the trace-id column was looked up and opened with no room (a user key: 16,186 bytes held for 12,606 granted; now `LOOK_BYTES + READER_BYTES` first, as `make_cols`). The second campaign (R6, Q3 to Q6, those three planted back as Q10 to Q12, V6, V7): 7 of 8 caught; Q6 NOT CAUGHT (the key of `holds` has the length of a trace id, 4 bytes for `chat`, less than what the work's map reservations leave spare). The test then also asks a chat of a trace with a 2,000-byte id (ids have no limit of their own); the third campaign: Q6 caught, V6 and V7 pass. **So every plant of these fixes is caught: 16 of 16** (Q1 to Q12, R2, R3, R6, R12); V6 and V7 pass. (A baseline of the third campaign first failed with Q6's own 108 cases: the scratch copy had reused a build of the main checkout where Q6 was planted by hand; `docs/agents/lessons.md`.)

*The review of gate 4c (2026-12-04, `c3e9281` over `66a4ba7`; `/tmp/magpie-review-gate4c.md`, not in the repo).* Its findings 1 and 2 are MAJOR 1 and MAJOR 2 above, inherited from `66a4ba7` and already fixed on this branch. Its probe, run on this head with two asserts adapted (`rereview-g4/review-4c-probe-adapted.rs.txt`: on Direct a stop for room is the right result, as Direct has no fallback; the largest allocation is checked for each policy; output `review-4c-probe-on-head.txt`): on Direct no allocation over 1 MiB (the test's own fuel log), the phrase of 3,000 absent words stops for room under 4 MiB and under 1 MiB, Adaptive gives the answer of pieces off, and the cold count at fuel 1 reads no `.fast` file (it read 2, 1,308 bytes). New in this round, each with a test that failed first:

| Finding | The test | Before | After |
|---|---|---|---|
| The setup of the slots of `Lists` (a cursor slot in the text field and in W and the places, for each different word) was reserved but not paid in fuel (the review's "charge their initialization") | `tests/fuel.rs` `the_setup_of_the_slots_of_a_phrase_is_paid`: 3,000 absent words next to a key, Direct, 64 MiB of room; the GROW charges between the key's LOOK and the first word's LOOK | 32 steps for 9,000 slots (`rereview-g4/slots-setup-before.txt`) | one GROW step for each slot, before they are made |
| Found by the probe on this head, masked before by the slot arrays: gate 4's whole answer made its per-word buffers with no reservation in the search budget: the matcher (`matches_in`) a list for each word before its first look-up (5,592,000 bytes for 3,000 absent words), D its tables of each word and its list of stitches for each word (393,216 and 1,118,400 bytes for a phrase of 600 words) | `tests/alloc_whole.rs`: the policy Whole, a search budget of 256 KiB, the largest allocation inside the fast search (`testing::IN_FAST`) | 5,592,000 and 1,118,400 bytes (`rereview-g4/whole-lists-before.txt`) | each reserved before it is made; no room: the scan answers the segment, with the answer of pieces off |

Tantivy's phrase scorer, which the scan runs for today's query, also makes a list for each word (1,916,928 bytes for 600 words), as with pieces off: the named exception of point 5, not changed. D's table of each word was made by a `collect` of results, which does not know its length and grew past the reserved count (393,216 bytes for 600 words): it is now made with the reserved capacity.

*Planted for these two rules* (`plant-rereview-g4.py`, rows `"gate 4c review, the two rules"`, raw `rereview-g4/replant-4c.json`): Q1 (the slots of `Lists` with no room), Q8 and Q9 (the cold check reads before its charge), Q13 (the setup of the slots not paid), Q14 (the matcher's lists with no room), Q17 (the kept answer of the check not used): all caught; V6 and V7 pass. **Q15 and Q16 NOT CAUGHT** (D's tables and its lists of stitches with no room): under the test's search budget of 256 KiB the matcher's lists are refused first, the scan answers, and D never runs; a budget large enough to reach D is also larger than D's single allocations, so a check of the largest allocation cannot see them. Their code is fixed; the missing test is an accounting of the whole answer at each allocation (the live bytes of the fast search against its reservations), as `tests/alloc_direct.rs` does for the direct path: on the list of ANU-81. `tests/fast.rs`: two tests set a search budget of 1,000 bytes for "cells made, then D does not fit"; a cell of 15 words now reserves its lists first (15 x 1,888 bytes), so they set 40,000. `docs/DESIGN-PIECES.md` no longer says that the check of a recipe "opens `r` for that check only ... (an accounted baseline cost)".

*A limit kept (the re-check of `a0d253e`, 2026-12-04; decision B: no code change now).* Not every buffer of the direct path is reserved: the look-up and open of the trace-id column (`narrow.rs` `Ids::of`, for a key that is not the trace id) reserves a FIXED 9,216 bytes (`LOOK_BYTES + READER_BYTES`), and on a large segment whose trace ids are in time order (default options; every store with `cluster_by_trace`) its ordinals use the blockwise-linear codec, whose open makes a record for each 512 values: a measured open peak of 31,568 bytes at 200,002 spans and 78,448 bytes at 500,002 spans (368 bytes with random ids, bit-packed), so the direct path holds more than it reserved there; the answers are right at every budget. Evidence (outside the repo): `~/magpie-work-notes/2026-12-04/recheck-gate4.md` finding 1, its tests and logs in `~/magpie-work-notes/2026-12-04/recheck-g4-evidence/run2/` (`tests/review_trace_column_default.rs`, `job-e-review-tests.log`). `tests/alloc_direct.rs` does not see it: its segment has a few spans, and the open makes 5,866 bytes there. The fix (read the codec and the rows of the ordinals from the header, as `values_cost` does, and reserve by the blocks) goes to gate 6 integration, with the re-check's test as the test that fails first (ANU-81).

*Limits of these tests.* The map reservations are upper bounds (`table`), so a missing reservation smaller than their spare room is not seen; the long trace id makes the buffers of an id's size visible, not every small one. `LOOK_BYTES` (8 KiB) bounds the decoded block of the columnar's directory and its list of ranges for the stores tested; a store with many attribute columns has more names in a block (16 bytes of ranges each): not measured. The cold check of the recipes does its directory look-up (a few KB, freed at once) before the direct path's grant: paid in fuel, not reserved. A test store is local (mmap): a directory that copies a list at its open (S3, a cache) gives a cursor more heap than these tests see.

*Tests after the re-check of `a0d253e`* (the limit above written down, the model test's Direct check with fuel enough, the cold sweep at and above one charge; each run in a slot of `slot.sh`): the focused gate 4 tests 46 passed, 0 failed; the core suite (`--test-threads=4`) 413 passed, 0 failed; the `pieces-default` model test 21 passed, 0 failed; each exit 0 (logs `~/magpie-work-notes/2026-12-04/gate4-final/`). Not run on this head: server, bench dev, Node, Python. Not added (each more than about 30 lines): a test that fails when D's table reservations in the whole answer are removed (ANU-81).

*Suites* on `61dce13` (after the merge of main and the fixes of the re-review and of the gate 4c review; low priority, two test threads): core 413 passed, 0 failed (plain) and 413 passed, 0 failed (`pieces-default`); server 113 passed, 0 failed (S3 tests skipped: no MinIO); `cargo check --workspace --all-targets` exit 0 (one warning, `load.rs:95`, from main). Not run on this head: bench dev, Node, Python.

*Suites* on `3dc98f1` (low priority, two test threads): core 390 passed, 0 failed (plain) and 390 passed, 0 failed (`pieces-default`); server 76 passed (S3 tests skipped: no MinIO); bench dev 22 ok, 0 wrong, plain and `PIECES=1`; Node 281 of 281; Python 27 of 27; `check-split.py` exit 0.

*The full measure again, after the fixes* (the stores loaded again by the bench of this branch at `47137de`; searched by `tests/real_search.rs` built from the same engine code; one data set at a time, at low priority, next to the planted-bug campaigns: a direction only; raw `results/anu72-step3/search-review-g4-<set>.json`; tables `gate4b/full-table.py search-review-g4`). "The same" is stronger now (A4): the count and the ids, every field of the newest 50 rows (60-character previews and whole texts), and every page of 20 rows with its cursor, to the end (at most 50 pages). On six data sets, 1,596 queries: **0 answers differ, 0 rows differ, 0 pages differ** (2,053 to 3,609 pages walked for each set; 28 to 54 walks stopped at 50 pages). `real-swe-smith-full-history` is NOT measured after the fixes: with the walk of pages it takes longer than the 2 hours a background job may run here (it ran 1 hour 28 minutes and was stopped; before the fixes it gave 266 queries, 0 different). The command for it: `SEARCH_ON=<store with pieces> SEARCH_OFF=<store without> SEARCH_OUT=results/anu72-step3/search-review-g4-real-swe-smith-full-history.json SEARCH_N=12 nice -n 15 cargo test --release -p magpiedb --test real_search -- --ignored --exact search --nocapture`.

| Data set | spans | segments | queries | answers not the same | kinds over 1.5 (count) | count on / off, all kinds but gate 5 (geometric mean) | newest 50 | count on 4 threads |
|---|---|---|---|---|---|---|---|---|
| `small` | 809,982 | 3 | 266 | 0 | 11 of 22 | 1.47 | 1.23 | 1.27 |
| `heavy` | 126,502 | 8 | 266 | 0 | 4 of 22 | 1.04 | 1.15 | 1.13 |
| `real-wildchat` | 454,445 | 7 | 266 | 0 | 7 of 22 | 1.05 | 1.12 | 1.26 |
| `real-swe-smith` | 341,370 | 4 | 266 | 0 | 8 of 22 | 1.38 | 1.22 | 1.32 |
| `real-lmcache` | 48,034 | 11 | 266 | 0 | 4 of 22 | 0.73 | 0.78 | 0.80 |
| `real-lmcache-new` | 48,034 | 3 | 266 | 0 | 10 of 22 | 1.64 | 1.35 | 1.45 |

| Kind (count on / off [direct segments, stopped for no fuel]) | `small` | `heavy` | `real-wildchat` | `real-swe-smith` | `real-lmcache` | `real-lmcache-new` |
|---|---|---|---|---|---|---|
| word | 3.89 | 1.73 | 2.47 | 2.50 | 2.19 | 2.21 |
| phrase of 2 to 4 words inside a piece | 1.24 | 0.43 | 1.52 | 1.28 | 0.73 | 1.99 |
| phrase of 2 to 6 words over a cut | 1.96 | 1.22 | 1.72 | 0.91 | 0.64 | 1.50 |
| phrase of 10 to 20 words inside a piece | 1.58 | 1.44 | 2.49 | 1.67 | 1.56 | 0.95 |
| phrase of 10 to 20 words over a cut | 2.59 | 1.60 | 1.80 | 5.56 | 0.23 | 2.62 |
| phrase over two cuts (a whole piece and words on both sides) | 1.68 | 0.97 | 1.78 | 1.02 | 0.03 | 1.02 |
| contains of one word | 1.11 | 1.04 | 1.04 | 0.87 | 0.96 | 0.97 |
| prefix of one word | 2.03 | 1.28 | 1.79 | 1.15 | 1.50 | 1.69 |
| contains of several words (gate 5: the scan) | 423.46 | 746.82 | 15.54 | 194.50 | 305.84 | 48.84 |
| word, with the trace id of its span | 0.43 [180, 0] | 0.31 [180, 0] | 0.24 [180, 0] | 0.54 [204, 0] | 0.37 [220, 0] | 0.61 [191, 0] |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 1.04 [180, 0] | 0.54 [180, 0] | 0.53 [180, 0] | 1.22 [182, 0] | 0.37 [188, 0] | 3.00 [182, 0] |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 1.17 [180, 0] | 1.36 [180, 0] | 0.56 [180, 0] | 2.26 [180, 0] | 1.54 [207, 0] | 2.46 [180, 0] |
| phrase of 2 to 6 words over a cut, with the hour of its span | 1.64 | 0.65 | 1.15 | 1.30 | 0.86 | 1.11 |
| phrase of 2 to 6 words over a cut, with the session id of its span | none | none | none | none | none | none |
| phrase of 2 to 6 words over a cut, with the user id of its span | 5.47 [51, 301] | 1.26 [194, 541] | 1.13 [23, 399] | 4.64 [94, 278] | 1.38 [350, 27] | 5.58 [224, 65] |
| word, with the session id of its span | none | none | none | none | none | none |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 0.52 [180, 0] | 0.95 [180, 0] | 0.30 [180, 0] | 0.37 [180, 0] | 0.43 [187, 0] | 3.89 [180, 0] |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 0.49 [180, 0] | 1.09 [180, 0] | 0.58 [180, 0] | 2.24 [180, 0] | 2.30 [180, 0] | 2.89 [180, 0] |
| phrase of 10 to 20 words over a cut, with the session id of its span | none | none | none | none | none | none |
| word, with the user id of its span | 2.51 [450, 0] | 0.67 [1037, 0] | 1.43 [1120, 124] | 0.82 [765, 0] | 0.51 [391, 0] | 0.75 [419, 0] |
| word, with the hour of its span | 1.32 | 1.06 | 0.92 | 1.15 | 1.11 | 1.11 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 3.70 [45, 311] | 2.34 [218, 465] | 1.21 [29, 417] | 4.19 [64, 303] | 1.08 [346, 49] | 4.56 [236, 47] |
| phrase of 10 to 20 words over a cut, with the hour of its span | 1.71 | 2.09 | 1.11 | 2.27 | 0.34 | 1.40 |
| contains of one word, with the trace id of its span | 1.21 | 1.06 | 1.10 | 0.88 | 1.19 | 1.08 |
| contains of one word, with the user id of its span | 1.07 | 1.07 | 1.01 | 0.89 | 1.06 | 1.01 |
| contains of one word, with the session id of its span | none | none | none | none | none | none |
| contains of one word, with the hour of its span | 1.05 | 1.13 | 0.99 | 0.88 | 1.10 | 1.01 |

What changed against the first measure (count on / off, a direction):

| Kind (count on / off: the first measure -> after the fixes) | `small` | `heavy` | `real-wildchat` | `real-swe-smith` | `real-lmcache` | `real-lmcache-new` |
|---|---|---|---|---|---|---|
| a phrase of 2 to 6 words, with the trace id | 0.76 -> 1.04 | 1.31 -> 0.54 | 0.32 -> 0.53 | 0.99 -> 1.22 | 0.32 -> 0.37 | 2.57 -> 3.00 |
| a phrase of 10 to 20 words, with the trace id | 1.08 -> 1.17 | 1.29 -> 1.36 | 0.84 -> 0.56 | 2.64 -> 2.26 | 1.48 -> 1.54 | 1.70 -> 2.46 |
| a phrase of 2 to 6 words, with the user id | 14.03 -> 5.47 | 1.93 -> 1.26 | 1.21 -> 1.13 | 6.29 -> 4.64 | 1.41 -> 1.38 | 4.53 -> 5.58 |
| a phrase of 10 to 20 words, with the user id | 8.36 -> 3.70 | 3.35 -> 2.34 | 1.46 -> 1.21 | 9.83 -> 4.19 | 1.35 -> 1.08 | 4.54 -> 4.56 |
| one word, with the trace id | 0.48 -> 0.43 | 0.62 -> 0.31 | 0.32 -> 0.24 | 0.49 -> 0.54 | 0.35 -> 0.37 | 0.49 -> 0.61 |
| one word, with the user id | 2.64 -> 2.51 | 0.78 -> 0.67 | 0.91 -> 1.43 | 0.86 -> 0.82 | 0.98 -> 0.51 | 0.91 -> 0.75 |
| one word, no filter | 2.98 -> 3.89 | 1.20 -> 1.73 | 2.69 -> 2.47 | 3.01 -> 2.50 | 2.06 -> 2.19 | 2.21 -> 2.21 |
| a phrase of 10 to 20 words over a cut, no filter | 2.40 -> 2.59 | 1.49 -> 1.60 | 1.63 -> 1.80 | 4.87 -> 5.56 | 0.21 -> 0.23 | 2.27 -> 2.62 |
| a phrase of 10 to 20 words, with the hour | 1.55 -> 1.71 | 2.44 -> 2.09 | 0.99 -> 1.11 | 3.17 -> 2.27 | 0.35 -> 0.34 | 1.11 -> 1.40 |

A phrase next to a user id is faster than in the first measure (`small` 14.03 -> 5.47, `real-swe-smith` 9.83 -> 4.19); a likely cause, not measured: each call no longer walks the whole dictionary of trace ids (KEYS, B3). **D193's stop rule stays hit** (a direction): a phrase next to a user id up to 5.58 times pieces off, a phrase next to a trace id 3.00 on `real-lmcache-new` and 2.26 (long) on `real-swe-smith`; gate 4c (D300 to D307, on paper) is the plan. With the true charges of B3 the fuel of a call runs out more often: stops for no fuel in a run of the measure 612 (`small`) to 1,006 (`heavy`) (not comparable with the first measure: each query now walks its pages, more calls); the fuel `F` was set before the charges were true, and the timed run sets it again.

*Cold, and four calls at once, after the fixes* (`review-g4/cold-<set>-run<k>.json`, 3 runs; the same filters and steps as above):

| us of a query, median of 3 runs (on / off) | `small` on | off | on / off | `real-swe-smith` on | off | on / off |
|---|---|---|---|---|---|---|
| warm | 23.3 | 23.3 | 1.00 | 102.5 | 104.9 | 0.98 |
| first pass after a commit and a read-only refresh | 41.2 | 36.3 | 1.13 | 122.7 | 127.8 | 0.96 |
| four calls at once (wall time / all counts) | 33.9 | 17.8 | 1.91 | 92.6 | 32.7 | 2.83 |
| first pass after a merge (`purge_deleted`) | 54.5 | 40.1 | 1.36 | 547.6 | 649.5 | 0.84 |
| then warm, after the merge | 24.9 | 24.1 | 1.03 | 88.9 | 110.1 | 0.81 |
| first pass after a close and a read-only open | 70.4 | 56.3 | 1.25 | 126.6 | 132.3 | 0.96 |

`small`: span segments before the merge, after it, and new: 4, 4, 1; answers the same in all 3 runs

`real-swe-smith`: span segments before the merge, after it, and new: 5, 5, 1; answers the same in all 3 runs

Four calls at once are still slower with pieces on (1.91 and 2.83 times); B2 made the admission one step, not the lock of the reader state's cache (D305 of gate 4c is its plan).

## F78. The server before its first release (ANU-84): five gaps of the audit seen to fail, then fixed; the decode of a request is still not bounded

The audit of 2026-12-03 (a review by another model of commit 68ae631; item 2, the modes of new files, is another builder's) named six gaps; the cross-site write came from ANU-83's builder. Each fix here came after a test that failed on the code before it (`crates/server/tests/hardening.rs`), or, where a test needs a new flag, after a probe of the old binary; two gRPC parts were also checked by taking the fix out again ("planted").

| gap | seen before the fix | now (D) |
|---|---|---|
| A page of another site writes | `POST /v1/traces/delete` with `Origin: https://evil.example`, no keys: `200`; a form content type: `200` | `403 CROSS_SITE` on every write route and OTLP; `415` without JSON; same origin and no browser header: `200` (D260) |
| A small OTLP request maps to much | 100 spans and one 8 KiB resource value, 30 KB under a 64 KiB body limit: `200` (about 800 KiB of spans); 11 spans over a cap of 10: `200`; the same request in an import file: 102 spans imported | `413 MAPPED_TOO_LARGE` / `TOO_MANY_SPANS`, gRPC `RESOURCE_EXHAUSTED`, nothing written; the import skips the line (D261) |
| Errors quote the request | a marker email came back in a score error, a tenant header error and the import report (stdout and stderr, with `--mask`) | no marker in 16 kinds of bad request, OTLP partial success (HTTP, gRPC), the tenant header, three import formats and the import command (D262) |
| Admission after the body | the 81st HTTP export with a body that never ends: no answer in 5 s; gRPC with no key and a body that is not protobuf: `INTERNAL` "invalid varint" | the 81st gets `429` (scores too), gRPC `UNAVAILABLE`; no key: `UNAUTHENTICATED` before the decode, also for a body that never ends (D263) |
| No deadline for slow clients | old binary, default flags, each held 6 s: slow headers open, idle keep-alive open, slow body open (`results/anu84-hardening/slow-clients-2f8d1e4-defaults.txt`); SIGTERM waited for an idle gRPC connection (the probe had to be killed) | with 2 s deadlines: all closed, the slow body got `408`, the idle gRPC connection closed, SIGTERM ended at once (`slow-clients-5b98166-2s.txt`); a fourth connection over a cap of 3 waits until one closes (D264) |

**Planted.** gRPC without the first-byte deadline: a connection that sends nothing closed at 3.0 s (the age), not before 2.5 s: the test fails. Without the grace time of the connection age: a connection that sent half of the HTTP/2 preface was still open after 6 s. The first version of the first-byte deadline used tokio's `readable()`, which can be ready with no byte: the test passed only because the age closed the connection; the planted run showed it (`peek` now). An OTLP import without the check: 102 spans imported, the test fails.

**Measured, then fixed in the second round (below): the decode.** One OTLP/protobuf body of 16 MiB with 8,388,592 empty spans (2 bytes each on the wire): the server's peak memory footprint was 2,267,285,520 bytes (17,760,736 idle), and then it answered `413 TOO_MANY_SPANS` (`results/anu84-hardening/decode-empty-spans.json`, `decode-empty-spans.sh`; macOS `/usr/bin/time -l`, the footprint, not RSS). D261 counts after the decode. Up to 16 requests decode at a time (D263), so the worst case is 16 times that. A count of the messages in the body before it is decoded bounds it: built in the second round (D269).

**Limits.** One machine (an M-series Mac, 24 GiB, macOS 26.5), made-up requests, no load test: no many connections at once, no time measured. The deadlines are tested with 1 and 2 s; the defaults (30 s, 60 s, 10 min, 1024) are chosen, not measured. DNS rebinding and the decode: see the second round. S3 was not run. The memory of mapped spans per counted byte (D261) is not measured.

### F78, second round: the review of 65537bf (seven items), each seen to fail, then fixed

A review by another model (Codex) of `b6f1e59..65537bf` said "do not merge" with seven items. Each fix came after a test that failed on the code before it (`crates/server/tests/hardening.rs`), or a probe of the binary before it; where two deadlines could close the same connection, each fix was planted out and its test failed.

| item | seen before the fix | now (D) |
|---|---|---|
| 5. OTLP body timeout | a body that stopped got `408 BODY_TIMEOUT`, which the OTLP spec drops | `503` with `Retry-After: 1` and `Connection: close`; the JSON API keeps `408` (D264 note) |
| 1. gRPC cross-site | a gRPC frame as `text/plain` with `Origin: https://evil.example`: `grpc-status: 0`, a span written | HTTP `415` for any content type but `application/grpc`; `PERMISSION_DENIED CROSS_SITE`; no span written (D265) |
| 3. DNS rebinding | no keys, `Host: rebind.example`, same-origin headers: `200 {"written":1}` (binary probe) | `403 HOST_NOT_ALLOWED` on every route, gRPC by `:authority`; `localhost`, `127.0.0.2`, `[::1]` and `--allowed-host` names pass; keys: no check (D266) |
| 6. echoes | `it is 987654321012345`, `cursor is from the list of <email>`, `start_time 987654321012345 is not a time` (report and stderr), and tonic's quote of `grpc-encoding` | none of them; an unknown shape of message is `refused (a reason that is not shown)` with its hash (D267) |
| 7. oversized gRPC | 65,537 bytes over a 65,536 limit: `OUT_OF_RANGE` (sent again for ever) | `RESOURCE_EXHAUSTED TOO_LARGE`, on the wire and after gzip (D268) |
| 2. decode memory | one span with 200,000 empty attributes (400 KB) under an 8 MiB budget: decoded, `200`; the same as a JSON import line: imported | `413 DECODE_TOO_LARGE` before the decode (HTTP protobuf and JSON, gRPC, scores, import); 200,000 empty spans: `413 TOO_MANY_SPANS` before the decode (D269) |
| 4. forced gRPC age | an export whose message came 2.5 s into the call, age 1 s: `UNKNOWN` "transport error", nothing written | the export ends and is written; the next export on the channel is taken (D270) |

**Planted.** A forced close at the age in `serve::grpc`: the export test fails with `UNKNOWN`. No first-request deadline: a gRPC connection that sent nothing was still open after 6 s. The counter's walk equals a count made from the decoded request by the same rule (unit test), and two decodes that do not fit the budget together run one after the other (unit test).

**Measured: the decode budget** (`results/anu84-hardening/decode-budget.json`, `decode-budget.py`, commit c98ade0; macOS footprint peak, 24 GiB Mac; server defaults). Idle 17.7 MB. One 16 MiB body of 8,388,592 empty spans: `413`, peak 35 MB (2.27 GB before D269). 16 of them at once: all `413`, peak 297 MB (their 16 bodies are read before they are counted). One request with one span and 3,500,000 empty attributes (7 MB; it fits the 512 MiB budget): `200`, peak 256 MB. 16 of those at once: all `200` in 1.4 s, peak 3.75 GB, which is not decodes at once:

**Measured, then capped in the third round (below): the macOS allocator keeps a freed long list** (`allocator-retention.json`, `allocator-retention.py`, commit 625b4ec; and the ignored test `the_allocator_keeps_a_freed_long_list`). After a decode of one very long list of small messages, the system allocator keeps the freed block (`MALLOC_LARGE (empty)` in `vmmap`, dirty) and does not use it for the next one. 30 requests of one span with 1,000,000 empty attributes, one after the other: 16.8 MB, then 635 MB, 1.2 GB, 1.8 GB after 10, 20, 30, nearly all of it such blocks (no plateau in 30). 16 requests of 3,500,000, one after the other: 3.4 GB (2.0 GB of such blocks), about what 16 at once gave. A plain decode with prost on one thread, ten times, with no server: 65 MB to 680 MB (the ignored test). Ordinary batches do not grow so: 8,192 spans with 10 attributes (2.5 MB), 30 times: 356 MB, 625 MB, 548 MB, with 31 to 40 MB of such blocks. So a client can grow the memory of a server on macOS by sending, again and again, requests with very long lists that fit the budget. Not measured on Linux (glibc gives large blocks back with `munmap`; not checked). Fixes not built: another allocator (a new dependency; a decision), or a cap on the length of one list in the count of D269.

**Limits** (with the review's "Later" list).
- Admission and the decode budget cover OTLP exports and scores. Deletes, purges and queries take no place, and a query's JSON body is not counted before it is read: a query of many empty objects in an `or` costs memory by its count (read right, or no keys). No query work budget (the first audit's item 6).
- The body timeout of a write counts from when the write has its place, not from its headers (README "Slow clients" says so); gRPC's deadline counts from the start, the wait included.
- The cross-site rule: `Sec-Fetch-Site` decides when it is there; a script that sends `same-origin` and another `Origin` passes (only a program can send that; a browser page cannot). As documented.
- The budget counts the decoder's memory by an estimate (protobuf exact by the schema, JSON at the largest struct per object), not the mapped spans (D261 bounds those by bytes of protobuf), and not the bodies read before the count (16 at most, each at most `--max-body-bytes`). No process-memory ceiling is claimed: see the allocator above.
- The host check is off on a non-loopback address with no `--allowed-host` and no keys.
- One machine, made-up requests, no load test. S3 was run against MinIO (9 tests), not real S3.

### F78, third round: a cap on the length of one list (D271)

Anurag's decision (2026-12-03): no other allocator; cap every list of a request before the decode, `--max-list-items` (default 10,000). Tests that failed first (`tests/hardening.rs`): `a_list_over_the_cap_is_refused_before_its_decode` (before: the request with 3,500,000 empty attributes got `200`; now it and the 1,000,000 one are `413 LIST_TOO_LONG` on HTTP and `RESOURCE_EXHAUSTED` on gRPC, as are lists of 10,001 of nine shapes, attributes of a span, the resource, the scope, an event; events; links; values of an array, a kvlist and a nested array, in protobuf, JSON and gRPC; lists of 10,000 and 20,000 spans in one scope are taken) and `the_list_cap_holds_for_imports_and_the_json_api` (before: an import line with 10,001 attributes was imported; now skipped, and the JSON API refuses an `or` of 10,001 filters, 10,001 `traceIds`, a `words` text of 10,001 words, also with escapes between them, and 10,001 scores; 10,000 `traceIds` are taken).

**Measured after** (`results/anu84-hardening/list-cap-retention.json`, `list-cap-retention.py`, commit 1b79367; the method of the second round; server defaults; direction only). Idle 16.9 MB.

| requests, one after another | answers | footprint after | freed large blocks kept | before the cap (second round) |
|---|---|---|---|---|
| one span, 3,500,000 empty attributes (7 MB), 16 times | `413` x 16 | 24.2 MB | 13.1 MB | 3.4 GB after 16 |
| one span, 1,000,000 empty attributes (2 MB), 30 times | `413` x 30 | 18.5 MB (after 10, 20 and 30) | 6.5 MB | 1.8 GB after 30 |
| 300 spans of 10,000 empty attributes (6 MB; every list at the cap, within the budget), 30 times | `200` x 30 | 245, 253, 258 MB after 10, 20, 30 | 17.2 MB, flat | not measured |
| 8,192 spans with 10 attributes (2.5 MB), 30 times | `200` x 30 | 309, 604, 599 MB | 10 to 46 MB | 356, 625, 548 MB |

The lists that the allocator kept are refused before the decode, and the worst shape the cap still takes (lists of 10,000 up to the decode budget) does not grow the kept blocks. Most of the footprint of the accepted requests is the store's own write memory (its writer heap and queue).

**Limits.** One Mac; not measured on Linux. The cap holds per list: a request of many lists of 10,000 is bounded by the decode budget (D269), not by this cap. The spans of a scope (up to `--max-spans-per-request`, 100,000) are a list the cap does not count: whether the allocator keeps such a list after many requests at that size is not measured (OPEN). Lines of the `magpie` and `langsmith` import formats are not counted (an attribute of a Magpie span is free JSON). A `words` text counts a part at each escape, so a text with escapes that are not spaces counts more parts than the engine makes (refused earlier, never later). Queries still take no place and have no work budget (the second round's limits).

### F78, fourth round: the review of a0419e0 (Opus), three items, each seen to fail, then fixed

An independent review (Claude Opus, fresh context) of `65537bf..a0419e0` said "merge after small fixes" with three items before release. Each fix came after a test that failed on the code before it; two were also checked with the old rule planted back.

| item | seen before the fix | now (D) |
|---|---|---|
| 3. host check in Docker and Kubernetes | as the image runs (`--allowed-host localhost`): `Host: 10.1.2.3:4318` got `403`, also with a valid key, and gRPC `PERMISSION_DENIED` | any IP address passes (a rebound page always sends its own name); no check with keys; a service name needs `--allowed-host` (README compose and Kubernetes examples, not run here) (D274; test `an_ip_address_passes_the_host_check_and_keys_turn_it_off`) |
| 2a. a field of one message twice (protobuf) | `array_value` 350 times with 10,000 values each: `200`, one decoded list of 3,500,000 (test `a_field_of_one_message_that_comes_twice_is_refused`) | `400` before the decode, HTTP and gRPC; two different fields of a oneof stay taken (D273) |
| 2b. any `"spans"` key skipped the cap (JSON) | an array of 10,001 under `"spans"` in an attribute: `200`; in a score: not counted (planted back: the test fails with `200`) | only `resourceSpans[].scopeSpans[].spans` of an OTLP body is skipped; scores and queries skip nothing (D273) |
| 1. the JSON count | the real decode of an `AnyValue` with an unknown key and 100 lists of 10,000 zeros took 52.4 MB where the count said 4.0 MB (`tests/budget_alloc.rs`, a counting allocator, on the old count) | every value and key counted, again per `AnyValue` around it; the real decode of seven bodies is never above the count (D272) |

**The count against the real decode** (`tests/budget_alloc.rs`, release build, the readers of the server; bytes allocated at the peak):

| body | body bytes | counted | decode peak |
|---|---|---|---|
| ordinary OTLP/JSON, 2,000 spans | 540,129 | 11,074,992 | 1,201,871 |
| an unknown key in an `AnyValue`, 100 lists of 10,000 zeros | 2,000,378 | 132,018,633 | 52,433,180 |
| the same under 1, 10, 30 nested `arrayValue`s | 2,000,406 to 2,001,218 | 196,027,011; 772,117,533; 2,052,416,133 | 84,437,318; 372,481,927; 1,012,627,087 |
| the same with the key `value` written with an escape | 2,000,383 | 132,018,648 | 52,433,188 |
| 100 entity refs of 10,000 empty id keys | 3,006,065 | 70,128,295 | 39,334,404 |
| a score with 100 lists of 10,000 zeros | 2,000,255 | 68,009,751 | 52,434,313 |

An ordinary OTLP/JSON body is now counted at about 20 times its bytes: with the default budget of 512 MiB, an ordinary JSON body of up to about 25 MB fits (bodies are at most 16 MiB), and fewer large JSON bodies decode at once than before. [Corrected in the fifth round: that held for the one ordinary body above (20.5 times). Four more ordinary shapes counted 8.0 to 40.7 times, and a dense batch of 15 MiB got `413`.]

**On the server** (`results/anu84-hardening/review3-probes.json`, `review3-probes.py`, commit abd7ef2; peak footprint of a fresh server per case; idle 17.8 MB). The reviewer's 2 MB OTLP/JSON body with 30 nested `arrayValue`s: `413 DECODE_TOO_LARGE`, peak 20.3 MB (the reviewer's measure on a0419e0: `200`, 1.04 GB). Its 16 MB score body of zeros: `413 DECODE_TOO_LARGE`, peak 34.4 MB (reviewer: `400` after the decode, 298 MB). The protobuf body with `array_value` 350 times, 16 times: `400` each, peak 25.4 MB, 24.2 MB kept after the 16 (reviewer: `200`, 1.7 GB kept). One list of 10,001: `413 LIST_TOO_LONG`. The reviewer's numbers were not run again here; its probes are not in this repo.

**A flaky test seen.** `a_very_deep_body_of_the_json_api_is_an_error_and_the_server_goes_on` failed once with "the server ended" while it started the binary, and passed the next four times (two runs alone, two in larger runs). Its stderr went nowhere; now the tests that start the binary print it. The likely cause (not proven): macOS gives ports in order to every process, so a port that a test picked and released can be taken by another process on this machine before the server binds it.

**Limits** (the review's "Later" list, for Linear ANU-81, and what stays):
- At SIGTERM, a gRPC connection whose first request has not arrived is dropped, not closed gracefully (`serve.rs`; also at the age when `--header-timeout` is longer than `--grpc-max-connection-age`). A client whose HEADERS come only with its first data byte gets a reset; grpc-js and grpc-go send again, a client that reports UNKNOWN does not. A small window.
- Any request marks a gRPC connection as served, also a refused one (no key, a wrong host): a client with no key can hold a connection place until `--grpc-max-connection-age` (10 min); 1,024 such connections fill the port. Fix: mark it only when the door admits a request, or an idle deadline.
- HTTP/2 receive buffers are not in the budget: hyper's windows are 1 MiB per connection and per stream, so 1,024 connections can buffer about 1 GiB of unread data (not measured).
- `budget::protobuf` refuses wire types 3 and 4 (groups), which prost skips in unknown fields: a valid but unusual body gets `400`. No OTLP encoder sends groups.
- Scores are still read into a `serde_json::Value` before a `Score`: their count (64 bytes a value, 1 KiB a score) bounds it, a typed reader would make it smaller.
- `AnyValue` is still read through serde's `flatten`: the copies are counted, not removed; a reader with our own visitor would remove them. Until then an ordinary JSON body counts at about 20 times its bytes. [Fifth round: 8.0 to 40.7 times then; 6.0 to 20.4 times now.]
- The README's compose and Kubernetes files were not run here (no Docker or Kubernetes on this machine); the host rule they need is tested on the binary.
- One Mac; not measured on Linux; the bodies are made up; no load test.

### F78, fifth round: the re-check of 0cd08d6 (Opus), three items, each seen to fail, then fixed (D275)

An independent re-check (Claude Opus, fresh context) of `a0419e0..0cd08d6` said "merge after small fixes": the fourth round's items 2 and 3 hold, and its JSON count (item 1) had two holes and an over-count. Each fix came after a test that failed on 0cd08d6's code (`tests/hardening.rs`, run with the old `src/` and the new tests).

| item | seen before the fix (0cd08d6) | now (D275, 8951c41) |
|---|---|---|
| 1. the array form of a struct | serde reads a struct also from a JSON array of its fields, and the count followed objects only. An attribute `["k", v]` whose `v` is 30 nested `arrayValue`s written `[[..]]` (2 MB): counted 68 MB, decoded 1.01 GB, the server answered `200` at a peak of 1.04 GB. 16 MiB of spans written `[]`: `413 TOO_MANY_SPANS` only after the decode, peak 1.51 GB | an array directly in an array is a `400` before the decode (`an array directly in an array`), on HTTP and on an `import` line: peaks 20.3 and 35.1 MB (tests `the_array_form_of_a_struct_is_refused_before_its_decode`, `budget_alloc.rs`) |
| 2. the spans of a JSON body | the JSON span count was always 0: 16 bodies of 800,000 `{}` spans (2.4 MB each) were each decoded, then refused; peak 3.40 GB, 3.2 GB kept after them (1.0 GB of it freed large blocks the allocator keeps) | the items of `resourceSpans[].scopeSpans[].spans` are counted before the decode: `413 TOO_MANY_SPANS` at once, peak 18.9 MB, 17.9 MB kept. Test `json_spans_are_counted_before_the_decode`: 100,001 spans and a bad field gave `400` from the decode before, `413` now |
| 3. the over-count | each object priced as a span (528 bytes): ordinary batches counted at 8.0 to 40.7 times their bytes, where the decode takes 1.1 to 2.6 times. The re-check's batch of 15 MiB (8,872 spans, 40 small int attributes each) was counted at 658,617,912 bytes (the message of the test below on that code): `413 DECODE_TOO_LARGE`, which an exporter drops | option A (Anurag): each object costs the struct it becomes. The same batch: `200`, peak 139 MB (test `an_ordinary_json_batch_near_the_body_limit_is_taken`) |

**The count against the real decode** (`results/anu84-hardening/json-count-factors.txt`: `tests/budget_alloc.rs`, release build, a counting allocator; x = times the body):

| body (made up) | body bytes | counted before (x) | counted now (x) | decode peak (x) |
|---|---|---|---|---|
| ordinary, 2,000 small spans | 540,129 | 11,074,992 (20.5) | 7,360,944 (13.6) | 1,201,871 (2.2) |
| HTTP server spans, 10 attributes, 4 MiB | 4,195,417 | 97,530,862 (23.2) | 54,799,070 (13.1) | 8,184,334 (2.0) |
| DB spans, 3 attributes and 5 events, 4 MiB | 4,195,143 | 113,730,318 (27.1) | 63,263,038 (15.1) | 8,811,628 (2.1) |
| GenAI spans, prompts of 1.7 KB, 4 MiB | 4,195,641 | 33,704,942 (8.0) | 25,089,246 (6.0) | 4,819,274 (1.1) |
| 40 small int attributes a span, 4 MiB | 4,195,149 | 170,651,966 (40.7) | 85,559,342 (20.4) | 10,703,818 (2.6) |
| the same, 15 MiB | 15,730,189 | 639,896,896 (40.7) | 320,821,952 (20.4) | 40,405,105 (2.6) |

The bodies of the fourth round (nested `AnyValue`s with lists of zeros, now in objects: OTLP/JSON refuses lists of lists) and both score bodies are still never above the count. **Correction of the fourth round** ("about 20 times", "up to about 25 MB"): that held for its one ordinary body only. Now an ordinary OTLP/JSON batch counts 6.0 to 20.4 times its bytes in the shapes measured, so with the default budget of 512 MiB one body of each of them fits up to the body limit of 16 MiB (20.4 x 16 MiB = 342 MB). Memory stays capped by the budget: a body whose count is over it is `413 DECODE_TOO_LARGE`.

**Scores and queries** use the array form too (a request struct as an array), and their count (`budget::json`) follows every array in either form: a score body `[[score]]` counts 68,008,639 against a decode of 52,433,803 (`budget_alloc.rs`), and `[{"or": [10,001 filters]}]`, `[[10,001 trace ids]]` and `[[10,001 scores]]` get `413 LIST_TOO_LONG` (test `the_list_cap_holds_for_imports_and_the_json_api`). These held on 0cd08d6 too: no fix was needed.

**On the server** (`results/anu84-hardening/recheck-probes-0cd08d6.json` and `recheck-probes.json`, `recheck-probes.py`, run back to back on the binaries of 0cd08d6 and 8951c41; peak footprint of a fresh server per case; idle 17.6 to 17.8 MB):

| body | bytes | 0cd08d6 | 8951c41 |
|---|---|---|---|
| attribute `["k", v]`, 30 nested `[[..]]` | 2,000,934 | `200` (its span refused: no start time), peak 1,040 MB | `400`, 20.3 MB |
| 5,592,000 spans `[]` | 16,776,048 | `413 TOO_MANY_SPANS` after the decode, 1,512 MB | `400`, 35.1 MB |
| 800,000 spans `{}`, 16 times | 2,400,048 | `413` x16, 3,398 MB; kept 3.2 GB | `413` x16, 18.9 MB; kept 17.9 MB |
| dense batch, 8,872 spans of 40 int attributes | 15,730,185 | `413 DECODE_TOO_LARGE`, 34.0 MB | `200`, 139.0 MB |

**Limits:**
- A JSON body that serde would read (a struct in the array form) is now a `400`. The OTLP/JSON spec writes every message as an object, and no encoder we know writes the array form; a hand-made body gets the `400`.
- The count is still loose: 6 to 20 times the body against a decode of 1.1 to 2.6. It keeps 64 bytes for every value and key, also outside an `AnyValue`, where serde allocates nothing for a key of a struct. A tighter count needs a measure of each reader path (for ANU-81).
- Denser shapes than the ones measured (more, smaller attributes) count more; not measured. One Mac; not measured on Linux; the bodies are made up; no load test. [Sixth round: arrays in attributes measured; a list of one item was below the count, fixed.]

### F78, sixth round: the re-check of dfc6731 (Opus): a list of one item, seen to fail, then fixed (D276)

A fresh re-check (Claude Opus, fresh context) of `0cd08d6..dfc6731` said "merge after small fixes". The fifth round's three fixes hold on the real binary: an OTel JS JSON exporter that sent array attributes (29 `arrayValue`s, no `[[`) had 6 of 6 spans stored, and 16 bodies of 800,000 spans were refused at about 18 MB. It found one body shape whose decode was above its count: a list of one item. A Rust `Vec` that holds one item has room for 4 (`RawVec` starts at 4 for items of 1 to 1,024 bytes; serde_json and prost give no size hint), and the count gave 2. The protobuf count has the same rule, and failed here with the same body. Each fix came after the test failed (`tests/budget_alloc.rs`, which now also measures each body as protobuf, and four bodies with lists of one).

| body (made up, within every default cap) | count before | count now (D276) | decode peak |
|---|---|---|---|
| JSON: 10 resources x 10,000 scopes x 1 span `{}`, 1,500,189 bytes | 107,505,211 (decode 1.18 times it) | 160,307,979 (0.79) | 126,573,184 |
| JSON: 10,000 resources x 1 scope x 1 span, 320,019 bytes | 15,190,771 (1.14) | 23,030,979 (0.75) | 17,383,936 |
| JSON: 10 x 10,000 scopes x 1 span of 1 link, 2,700,189 bytes | 150,405,211 (1.12) | 224,007,979 (0.75) | 168,173,184 |
| protobuf: 10 resources x 10,000 scopes x 1 span, 400,040 bytes | 78,802,144 (1.61) | 131,604,912 (0.96) | 126,573,184 |
| protobuf: one span with one attribute, 44 bytes | 1,188 (1.92) | 2,308 (0.99) | 2,280 |

The fix: the first item of a list counts twice more, in both counts (4 times the struct; the others still twice). **What it costs** ordinary batches (`results/anu84-hardening/json-count-factors-d276.txt`; before: `json-count-factors.txt` and the "before" lines of the new file):

| batch | JSON count, times the body | protobuf count, times the body | protobuf decode, times the body |
|---|---|---|---|
| ordinary, 2,000 small spans | 13.6 -> 14.1 | 7.8 -> 8.9 | 5.2 |
| HTTP server spans, 10 attributes | 13.1 -> 13.2 | 4.8 -> 5.1 | 4.0 |
| DB spans, 3 attributes and 5 events | 15.1 -> 15.8 | 8.2 -> 10.5 | 6.8 |
| GenAI spans, prompts of 1.7 KB | 6.0 -> 6.0 | 1.5 -> 1.5 | 1.3 |
| 40 small int attributes a span, 15 MiB | 20.4 -> 20.5 | 11.9 -> 12.2 | 9.6 |

JSON +0.3% to +4.9%, protobuf +2.1% to +27.8%. The dense JSON batch of 15 MiB still fits the default budget (321,907,872 bytes). The JSON decode is at most 0.79 of its count in every body measured. The protobuf count has little room: its decode is 0.96 to 0.99 of the count in its worst shapes (lists of one, a tiny request, nested values).

**Arrays in attributes** (the re-check's later item 2, measured in the same test): each item of an `arrayValue` is in two `AnyValue`s and counts 3 times.

| JSON batch (made up) | body bytes | counted (times the body) | decode peak | with the default budget |
|---|---|---|---|---|
| 10 arrays of 5 ints a span, 15 MiB | 15,730,733 | 526,249,930 (33.5) | 30,561,632 | fits |
| the same, 16 MiB | 16,769,821 | 561,011,796 (33.5) | 32,294,517 | `413 DECODE_TOO_LARGE` |
| 1 array of 100 ints a span, 15 MiB | 15,730,863 | 603,706,193 (38.4) | 28,296,747 | `413`: refused above about 13 MiB |
| 10 arrays of 3 strings a span, 16 MiB | 16,770,901 | 451,786,266 (26.9) | 29,267,377 | fits |

**Limits** (for Linear ANU-81):
- Spans dense with arrays of small ints are refused near the body limit, as above (the re-check measured 39.0 times, refused above about 13.1 MiB, with its own span shape). The fix is the fourth round's limit: read `AnyValue` with our own visitor, with no `flatten`.
- `import` checks the items and the bytes of an OTLP line before its decode, not its spans (`import.rs`). An import has no span cap (`spans: u64::MAX`), and its decode is held by the byte cap (a quarter of `--memory-mb`), so nothing more is refused today; if an import gets a span cap, check `cost.spans` there before the decode.
- The test counts the sizes the program asks for. The allocator rounds small blocks up to 16 bytes, and a `realloc` can hold the old and the new block for a moment: the re-check modelled both for JSON (at most 0.78 of the count outside lists of one). Not modelled for protobuf, whose count has less room (above).
- One Mac; not measured on Linux; the bodies are made up; no load test.

## F79. Pieces, build step 3, gate 3d: a trace that was not in the cache learns its table again, and a second import rewrites no hour

**Status: BUILT, TESTED and COUNTED. Times: direction only** (other builders shared this machine all day: no time is in the files kept here; the seconds below are read from logs). Date: 2026-12-03. Base: `main` at `36b4888`. Branch `t3/gate-3d`. Design: `docs/DESIGN-PIECES.md` "Gate 3d", revision 2 (after the re-check of 3c). Decisions D246 to D249, D280, D281. One machine (macOS, Apple silicon).

**In plain words.** After gate 3c a text that did not change keeps its piece numbers, but only while the writer knows the trace from memory. After a restart, or when a trace had left the writer's memory, or on a second import, the trace did not share: every update of a span that others point to rewrote its hour whole, without pointers. A second import of `small` rewrote 88% of the trace hours. Now the writer reads such a trace from the store at its first write of a commit and learns its table again. A second import of `small` now rewrites no hour, keeps the texts, and its export is the export with pieces off.

**The paper design first (revision 2, the re-check of 3c, items 1 and 2).** (1) The load never makes an hour PLAIN: `Hour::Plain` means "rebuilt or dirty", and `Tables::lose` proves a loss there with no look, so a long whole text next to an owner and its pointers must not make its hour PLAIN (D280; the re-check's sequence is `a_mixed_hour_after_a_reopen`). (2) The load has four phases and publishes only in the last: admission from columns with a projection of the memory, the identities from the stored own values one document at a time, the recipes walked from their runs (never kept as a list), publish (D281). The memory estimate of revision 1 (38 bytes an entry) is replaced from the measured layout: 165 to 335 bytes an entry, 10 to 21 MiB for a trace at the table limit (D249, an estimate; the cache's weight is not a byte bound: gate 6).

**What was built.**

| Part | Where | What it does |
|---|---|---|
| The load | `crates/core/src/load.rs` | A: one look of the trace in each segment of the last commit's searcher, the facts from columns with their piece parts from `p_*`, the counts, refusal over the limits (the weighted cache, the table limit, 4 Mi recipe numbers, 32 MiB projected). B: the stored documents with own pieces, one at a time: an entry for each own value (`hasher.piece` with the hour of the document), GLUED from the gap bits, the hash of each own-only text; refusal over 64 MiB of own text or on a doubt. C: the recipes from their runs: POINTED for a number of another document (none for the document's own, D159), the hash of each text with a recipe (`PieceHasher::text_of`). A refused load leaves nothing |
| The call | `store.rs` `Writer::load`, at the first write of a commit to a trace with no table (not new, not reset, not stale, option on, `next_piece > 0`, not in a replay) | the facts into the cache (with `Facts::summary`, as the commit does for a trace not in the cache), the tables into the pending trace, the projection into `uncommitted_bytes` |
| The table from the index | `plan.rs` `Tables::hour`, `learn`, `id`, `point`, `learn_text` | every hour with a live document gets a table, never PLAIN; `by_id` to the lowest live own number |
| Counts and a hook | `testing::PIECE_NAMES` 24 to 30; `testing::LOAD_LIMITS` | traces loaded, refused over a limit, refused on a doubt, documents read, bytes hashed, recipe numbers, pieces learned |
| Tools | `magpie-bench hours`, `reimport` (seconds and segments of each pass), `PIECES=1 bench/import/run.sh` | the trace hours that end whole; the second import through the server with its exports against the pieces-off direct load |

**The tests, and how each failed before.** "Before" is planted bug 0 of 3d (no load: the code of `main`). Every test has a control store with pieces off and checks I1 to I3 on what the index says (`tests/pointers.rs`).

| Test | Before (bug 0) | Now |
|---|---|---|
| 13 new tests in `tests/pointers.rs`: `row_1_after_a_reopen_with_a_load`, `a_reopen_then_the_parent_pattern_keeps` (in hour 3), `a_second_import_rebuilds_no_hour`, `a_mixed_hour_after_a_reopen` (the re-check's sequence: an unchanged owner kept, a changed pointed owner one rebuild, an hour move one rebuild), `an_owner_after_its_pointer_in_the_index`, `a_pointer_to_the_span_itself_loads_without_pointed`, `texts_of_pointers_only_load`, `a_large_recipe_is_refused`, `a_refused_load_leaves_nothing` (a refusal after entries were made, then a write, then a reopen), `a_trace_over_the_table_limit_is_not_loaded`, `many_traces_under_a_small_weighted_cache`, `a_trace_that_left_the_cache_loads_again`, `a_loaded_gap_is_no_glued_pair` | FAILED: all 12 that were there when bug 0 was planted (14 tests of `pointers.rs` with two older ones whose rule changes, and `model_cut`); `a_loaded_gap_is_no_glued_pair` came later, for bug 3 | pass |
| Five tests of 3b-2 and 3c whose rule gate 3d changes on purpose: `a_chat_reads_back_and_holds_the_invariants` (after a reopen the old trace loads: no whole text), `uncached_plain_trace_shares_again_only_when_it_fits` (renamed: a trace that fits the weighted cache again shares again), `row_2_after_a_reopen` and `a_trace_that_does_not_share_keeps_no_text` (the path of a trace that does not share, now through a refused load: `refusing`), `pieces.rs` `next_piece_survives_a_reopen` (an old trace after a reopen takes numbers) | their old assertions fail with the load, as intended | pass, with the rule of 3d |
| `tests/model.rs` `model_cut`: floors of loads (traces loaded at least 70, refused over a limit at least 90, documents read at least 140); the floors that loads take cases from at half of a run alone (row 2 hard 7, row 2 proved 17, whole because the trace does not share 225) | FAILED (no load) | pass: in a run alone 144 traces loaded, 185 refused (the small trace caches of the seeds), 283 documents read; one reopen in four of a cut seed writes whole texts with pieces off, so mixed hours are loaded too |
| `cut::tests` (the hash of a text from an iterator is the hash from a slice) | (new function) | pass |

**Planted bugs** (`results/planted-bugs-anu72-step3.jsonl`, step "3d": `results/anu72-step3/plant-3d.py`, in a scratch copy; runs `pointers`, `model` (`model_cut`), `unit`). 12 bugs: the design's list, the error of revision 1, and 0. **All 12 caught**; bugs 3 and 4 were NOT caught in the first round and got a test each, then were caught in a second round: 3 (GLUED set for every own pair: no test had a loaded owner with a gap between its own runs; `a_loaded_gap_is_no_glued_pair`), 4 (an identity made with hour 0: every load test wrote in hour 0; `a_reopen_then_the_parent_pattern_keeps` moved to hour 3).

| n | Bug | Caught by |
|---|---|---|
| 0 | no load (the code before gate 3d) | 14 tests of `pointers.rs`, `model_cut` |
| 1 | POINTED not set from the recipes of other documents | `a_mixed_hour_after_a_reopen`, `an_owner_moves_to_another_hour`, `row_1_after_a_reopen_with_a_load`, `model_cut` |
| 2 | POINTED set for a pointer inside one document | `a_pointer_to_the_span_itself_loads_without_pointed` |
| 3 | GLUED set for every own pair (gaps ignored) | `a_loaded_gap_is_no_glued_pair` (second round) |
| 4 | the identity of a loaded piece with another hour than its document's | `a_reopen_then_the_parent_pattern_keeps` (second round) |
| 5 | a deleted document is loaded | `an_owner_after_its_pointer_in_the_index`, `model_cut` |
| 6 | a refused load leaves what it made (published before phase D) | `a_refused_load_leaves_nothing` |
| 7 | the table limit not checked | `a_trace_over_the_table_limit_is_not_loaded` |
| 8 | the facts loaded with no piece part | 9 tests of `pointers.rs`, `model_cut` |
| 9 | the hash of a text with a recipe not made | `a_second_import_rebuilds_no_hour` |
| 10 | the end bytes left out of the hash of a loaded text | 4 tests of `pointers.rs` |
| 11 | an hour with a whole text made PLAIN by the load (the error of revision 1) | `a_mixed_hour_after_a_reopen`, `a_refused_load_leaves_nothing`, `uncached_plain_trace_shares_again_only_when_it_fits`, `model_cut` |

The planted bugs of 3b-2, of D170 and of 3c again on this code (the sharing rule of `Writer::apply` changed; `plant-3b2-at-3c.py`, `plant-d170.py`, `plant-3c.py`, each in a scratch copy): **3b-2: 24 of 24 caught; D170: 8 of 8; 3c: 12 of 13** (bug 7 has no path of its own, as in F75, D244). The code put back passed after the campaigns of 3b-2, D170 and 3d; the put-back run of the 3c campaign was stopped by a kill of this work (SIGTERM, not a failure), and the full suites below ran on the same source. Steps "3d", "3d, round 2", "3b-2 again at gate 3d", "D170 faster plan, again at gate 3d", "3c again at gate 3d" in `results/planted-bugs-anu72-step3.jsonl`.

**The counts (pieces on), before (`main` at `36b4888`: gate 3c, no load) and after.** `small`: 809,982 spans, 873,324,343 bytes of input and output text, 90,524 trace hours. Files: `results/anu72-step3/counts-3d/` (`counts-3d.sh`; counts and bytes only).

| Run | | trace hours rebuilt (end PLAIN) | documents written by rebuilds | text written again whole | texts kept | traces loaded / refused | load work |
|---|---|---:|---:|---:|---:|---:|---|
| second import of `small` (`magpie-bench reimport`, pass 2: every span upserted again in time order after a reopen) | before | 79,507 (87.8%) | 735,634 (0.908 per upsert) | 814.6 MB (93.3%) + 103,629 texts whole (66.5 MB) | 0 | — | — |
| | after | **0** | **0** | **0** | 828,029 (750.9 MB) | 90,000 / 0 | 623,065 documents read, 592.9 MB of own text hashed, 444,859 recipe numbers, 1,068,581 pieces learned |
| the live scenario of `small` with a reopen after half of the upserts | before | 23 | 166 | 0.16 MB + 1,320 texts whole (1.9 MB) | 329,003 | — | — |
| | after | **0** | **0** | **0** | 329,457 | 182 / 0 | 759 documents read, 0.69 MB hashed |
| `bench/import/run.sh small` with `PIECES=1` (`magpie-server import --pieces` of the shuffled export, then the same file a second time into the same store; `magpie-bench hours`) | after | trace hours that end whole: 0 of 90,524 after the import and 0 after the second import (90,503 hold a piece; 21 have no long text) | | | | | |
| | before | trace hours that end whole: 0 after the import (a new store: every trace shares), and 90,503 of 90,524 (99.98%) after the second import: no hour holds a piece any more | | | | | |

**Stop rule of gate 3d: the count rule passed; the timing rule is OPEN (busy machine, direction only).** The trace hours that end whole on a second import: 0% (rule: 5%; before 87.8%; `counts-3d/`). The time rule (the second import at most 1.5 times as long) was not measured: the machine was busy with other builders, the seconds seen in the logs of these runs are direction only, and no result file keeps them (`counts-3d.sh` drops every time field). It closes with a run on a quiet machine. (Corrected after the review of this section: it said "not hit" for both rules.)

**Exports and answers.** After both imports through the server the export of the store with pieces is the export of the direct load with pieces off (`run.sh` compares sorted lines by sha256: equal after the first import and after the second); its 8 checks are right.

**Store bytes after a second import vary with the merges at the close.** The first run of the after-code ended pass 2 with 9 segments and 1,359,799,725 bytes; a second run of the same code ended with 2 segments, 0 dead documents and 510,753,682 bytes (`reimport-small-after-run2.json`); the before-code ended twice with 6 segments, 48,136 dead documents and 567.9 MB. **An inference, not measured:** the extra bytes of the first run were most likely dead documents that merges had not removed when the store closed. The file of the first run has no count of dead documents (`reimport` recorded segments and dead documents from the second run on), so this is not proved. The live span count was right in all runs; one run is no measure of bytes here.

**What differs from the design.** (1) The tests are in `tests/pointers.rs` (D164). (2) The read cost is counted (documents read, bytes hashed, recipe numbers, pieces learned) but not timed. (3) The refusals are not remembered: a refused trace tries again at the next commit's first write (phase A reads columns only). (4) `magpie-bench hours` reads every stored span (`testing::pieces_of`): a measurement tool, not a part of the store.

**Suites (code `add7b00`, one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`).** `cargo check --workspace --all-targets`: rc 0. `cargo test --release -p magpiedb --no-fail-fast`: rc 0, 29 test binaries, 359 passed, 0 failed, 23 ignored. The same with `--features pieces-default`: rc 0, 359 passed, 0 failed, 23 ignored. `cargo test --release -p magpie-server --no-fail-fast`: rc 0, 16 binaries, 76 passed, 0 failed. The same with `--features magpiedb/pieces-default`: rc 0, 76 passed, 0 failed. (An earlier server run on the same source failed once in `a_very_deep_otlp_body_is_an_error_and_the_server_goes_on` at the start of its server while the machine was loaded; it passed 3 of 3 alone and in every later run. The cause is not proved; it is not in the code of this gate.)

**Limits.** One machine, busy: every time here is direction only. The second import and the restart are of `small` only (synthetic text, written in random time order, F28). The memory of a load: see "After the review" below (counted and tested with a counting allocator on synthetic shapes; real data OPEN). The cache's weight is not a byte bound (an entry counts an eighth of a span, a third to a sixth of its estimated bytes): gate 6. The P3 of the re-check of 3c (the hook `testing::PIECE_HASH` is reachable in a release build) is not changed here: it goes to the list of later hardening (ANU-81).

**After the review (Codex, at `fec5933`: merge after fixes; two major, one minor).** Each fix with a test that failed first (commit `8f73e8a`, on the code of `fec5933` with phase D made a function and no change of behaviour), then the fix (`2c30935`):

| Item | The test that failed first, and how | The fix | Now |
|---|---|---|---|
| M1: phase A made every fact, document and recipe list before it checked a limit | `store::tests::a_refused_load_stops_at_its_limit`, with a counting allocator of the unit tests (`load::counting`: the bytes each thread holds, and its peak). A trace of 20,000 spans under a cache of 8 spans: **held 22,833,417 bytes at its peak** before its refusal; a chat of 400 spans under 10 recipe numbers: **375,561 bytes** (limit of the test: 64 KiB) | The first pass of phase A keeps nothing but a count for each hour and refuses at the first span that takes a count over its limit; the second pass makes the facts; phase C reads the recipes again from the columns (no list of runs) | refused after 9 documents at 17,542 bytes, and after 1 document at 17,426 bytes; `Work::visited` (documents a first pass looks at) checked |
| M2: a fixed 450 bytes a span, and the same low number charged | `store::tests::a_load_holds_no_more_than_it_charges` (255, 257, 3,000, 16 and 15 spans in 1 to 5 hours, 0 to 20 tags of 32 bytes): 255 spans with 20 tags **held 587,145 bytes and charged 322,696** | D249 revision 3: every string and tag counted before it is made (`FactColumns::fact_bytes`; `fact` makes them with no room to spare and must match, byte for byte); the lists with exact room; the tables made with room for their entries (`Tables::reserve`, `load::table_bytes`); the running summary checked before each span (`Running::add_bound`) and the copy of its summary counted (`summary_bound`); the list of facts goes into the cache as it is (`Facts::of_loaded`); the charge is what the facts and tables hold by capacity | every case holds no more than it charges (255 spans: 512,843 held, 514,919 charged; 3,000 spans: 11,247,237 and 11,999,589) and charges no more than it counted; under half its charge every case is refused and holds at most the limit and one read of a stored document at its peak (one read: 13 KB, and 1.8 MB when it unpacks a block of 1 MiB that is not in the reader's cache) |
| m1: the timing stop rule called passed | — (a claim) | "count rule passed; timing rule OPEN" here, in D249 and in the design; the explanation by dead documents marked as an inference | — |
| D248's own-text limit had no test | `own_text_over_its_limit_is_refused` (a guard that was there: it passes on `fec5933`; bug 19 below is its proof) | — | refused at the first document over 100 bytes (the hook), row 2 decides |

`model_cut` after the fix: 143 traces loaded, 185 refused over a limit, 0 refused on a doubt (the facts were always what the first pass counted), 284 documents read. Layout guard: `plan::tests::the_layout_of_a_table` (the sizes D249 quotes; `table_bytes` of a table that `reserve` makes).

Planted bugs after the review (`plant-3d-review.py`, a scratch copy, one at a time; runs `pointers`, `model_cut`, `unit` and `load`, the two allocator tests): **20 bugs, all caught; 19 in the first round, bug 18 in a second.** Bugs 0 to 11 are the bugs of gate 3d again on the load of two passes: 12 of 12. Bugs 12 to 19 are the rules of the review: the limits checked only after the facts are made (M1), the recipe numbers not counted by the first pass (M1), the tags left out of the count of a fact (M2), the tables left out of the charge, the running summary not checked before each span, the copy of the summary left out of the count, the list of facts that grows as they come, the own-text limit not checked. Bug 18 (the list that grows) was NOT caught in the first round: the room of the summary's count hid the extra room of the list from the checks of the test. A check that the list the cache takes has room for exactly its facts (`2861c3b`) catches it. The code put back passed after each round. Steps "3d after its review" and "3d after its review, round 2" in `results/planted-bugs-anu72-step3.jsonl`. The bugs of 3b-2, D170 and 3c were not planted again: the sharing rule of `Writer::apply` did not change.

Suites after the review (code `664775c`, one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`): `cargo check --workspace --all-targets` rc 0; `cargo test --release -p magpiedb --no-fail-fast` rc 0, 29 test binaries, 363 passed, 0 failed, 23 ignored (the 359 of `add7b00` and the 4 new tests); the same with `--features pieces-default` rc 0, 363 passed, 0 failed; `cargo test --release -p magpie-server --no-fail-fast` rc 0, 16 binaries, 76 passed, 0 failed; the same with `--features magpiedb/pieces-default` rc 0, 76 passed, 0 failed.

**Still OPEN after the review.** The memory is tested on synthetic shapes on this Mac with macOS's allocator, not on a real data set. What the reader takes of its own (a block unpacked, its context, the column handles) is outside the count, and the blocks unpacked are not counted. The timing stop rule needs a quiet machine. The refusal after entries were made is tested in phase B only; no kill in each phase was run (the ordering argument of the review: nothing durable is written before the commit). The model runs cited here have no span read back by a rebuild during a replay: they are no proof of that case. The cache's byte budget is gate 6.

**After the re-review (Codex Astra, at `fafd112`: merge after fixes; M1 and m1 fixed, M2 mostly; one major, one rare).** The major, with a test that failed first (commit `db1d9d3`), then the fix (`1edf782`):

| Item | The test that failed first, and how | The fix | Now |
|---|---|---|---|
| Copies of one span on a pick of the summary (a `write` retried, D140): publication resolves the tie with whole copies of the span (`Tie`, its tags and strings), and a big trace clones them again into `last`; the count did not bound them | `store::tests::copies_on_a_pick_stay_inside_the_count`: spans with 128 tags of 32 bytes, an input and an output, written twice; 253 and 254 spans more; publication measured alone (it reads nothing, so no allowance for the reader). The root twice, the small path: **held 129,342 bytes and publication 26,390 more, over a count of 145,545**; the big path: **129,739 and 43,935 more, over 145,942** (charged 152,288). And a control with no copies, **refused under a limit equal to its own count** (145,547): the count was not the most its checks asked for | `Running::tied`: a load with copies on any of the five picks is refused before its summary is made (the trace does not share in that commit; the commit makes its summary as for any trace that is not in the cache). `Loaded::peak` is the most that any check asked for; `Loaded::publish` is the count of the step of publication, and the tests compare publication with it | the copies (on the root, and on a child's input and output picks) are refused; the controls load under no limit and under a limit at exactly their count (198,343 bytes on the big path), and publication stays inside it (held 129,741, publication 16,630 more) |
| The count of publication (found by the test above once it compared publication with the count of that step, `Loaded::publish`, and not with the most of all checks) | `copies_on_a_pick_stay_inside_the_count`, a big trace with NO copies: **held 129,741 bytes and publication 16,630 more, over a count of 145,944** for publication (a probe of each step: the summary held 3 KB more for a moment than it keeps) | `Summary::facts` is a `BTreeSet`: std collects the keys into a list, sorts it with a scratch of up to as many, then fills nodes. `Running::summary_bound` counted one list; it now counts both lists and at most 70 bytes a key and 2 KiB of nodes (`81bf1ca`) | the same load: 146,371 bytes against a count of 160,118 |
| A span id of unusual length on a span that holds all five picks: each pick clones it, more than `Running::add_bound` allows (twice the fact) | — (a rare input: no real client sends such ids) | — | a known limit, on the list of later hardening (ANU-81) |

`model_cut` after the fix: 115 traces loaded (143 before), 233 refused over a limit or for copies on a pick (185 before; a refusal is tried again at the next commit), 0 on a doubt, 204 documents read. The model writes copies of spans (D140), so 28 of its loaded traces now take the path of a trace that does not share; the floors hold. The count 25 has a new name for this ("..., or copies of one span on a pick of the summary"); the result files of before keep the old name.

Planted bugs after the re-review (`plant-3d-review.py`, bugs 20 to 22 new, 16 and 17 on the code they now edit; a scratch copy; one at a time): **round 1: 2 of 5 caught** (16, 22). Bugs 17 (the summary's copy left out of the count), 20 (copies on a pick not refused) and 21 (the check of copies looks at the root only) were NOT caught: the test compared publication with `Loaded::peak`, the most of all checks, and a check of the second pass asks for more room than publication uses. With the test comparing publication with its own count (`Loaded::publish`), it failed on a load with no copies (the `BTreeSet` of `Summary::facts`, row above), and after that fix (`81bf1ca`) **round 2: 5 of 5 caught**. The code put back passed after each round. Steps "3d after its re-review" and "3d after its re-review, round 2" in `results/planted-bugs-anu72-step3.jsonl`.

Suites after the re-review (code `30d71c4`, one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`): `cargo check --workspace --all-targets` rc 0; `cargo test --release -p magpiedb --no-fail-fast` rc 0, 29 test binaries, 364 passed, 0 failed, 23 ignored (one new test: `copies_on_a_pick_stay_inside_the_count`); the same with `--features pieces-default` rc 0, 364 passed, 0 failed; `cargo test --release -p magpie-server --no-fail-fast` rc 0, 16 binaries, 76 passed, 0 failed; the same with `--features magpiedb/pieces-default` rc 0, 76 passed, 0 failed.

**Known limit (rare, ANU-81).** `Running::add_bound` bounds the picks a span may take by twice its fact. A span id of unusual length (the library takes any length; OpenTelemetry ids are 16 hex characters) on a span that holds the root, user, session, input and output picks is cloned into five of them: the check before that span can count less than it holds. The checks after it then refuse the load, but only after the copies are made. Not fixed here: the inputs that reach it are not sent by a real client.

## F80. Schema 13: no word list for `parent_span_id` and `tr_root_span_id` (no query read them). The store is 0.9% smaller on `small` and on `real-wildchat`; every checked answer is the same

**Status: BUILT, TESTED, MEASURED for bytes** (`results/schema13/`: `run.sh`, `table.py` -> `TABLES.md`, `summary.json`; `ledger.py` -> `query-checks.json`; `plant.py` -> `planted-bugs.jsonl`; `door.sh` -> `door.txt`). **No times**: other builders used this machine. Bytes are file lengths: they do not need a quiet machine, but the merges in the background can give another number of segments (`heavy`, below). Date: 2026-12-04. Ticket ANU-72. Base: `main` at `b001f2a` (schema 12); the branch `t3/remove-unused-id-indexes` was then rebased on `5feeb1e` (gate 3d; no conflict in code). Decision D282. One machine (macOS, Apple silicon, AC power).

**In plain words.** A word list is an index that finds the documents with a given value. Two id fields had one that no query ever used: `parent_span_id` (the parent of a span) and `tr_root_span_id` (the root span of a trace). Schema 13 does not write these two lists. `parent_span_id` is still kept with the span, and `tr_root_span_id` is still kept as a column, so every answer stays the same. The store is 4.6 MB (0.89%) smaller on `small` and 5.5 MB (0.94%) smaller on `real-wildchat`. A store of schema 12 is refused by a schema-13 build, and the other way round. The third free item of F74, `tr_id`, stays: seven places read it.

### 1. No query reads the two word lists

Searched on the rebased tree (`grep -rnE "PARENT_SPAN_ID|TR_ROOT_SPAN_ID|tr_root_span_id|fs\.parent_span_id|f\.parent_span_id|self\.parent_span_id" crates stress bench bindings`, test files left out):

| field | written by | read by | read as |
|---|---|---|---|
| `parent_span_id` (span index) | `span.rs` `to_doc` | `span.rs` `from_doc` (the stored document: `get_trace`, `get_span`, `trace_spans`, the export); `disk.rs` `idlists` (a tool, the stored value) | the stored value only |
| `tr_root_span_id` (traces index) | `trace.rs` (the summary) | `query.rs`: the long preview, the trace list, the `root` join; `score_agg.rs`: sums of scores by the root | the column only (`fast_fields().str`) |

- A root is found by `is_root` (a bool field: the `root` counts and the join in `query.rs`), not by the parent's terms.
- No code finds a field by a name from outside: `get_field` by name is used only by the schema check of an open (`span.rs`) and for a fixed list of number and flag columns (`store.rs`, the copy of a rebuild).
- `bindings`, `bench` and `stress` do not use either field. The server maps OTLP `parentSpanId` to the span's value (`genai.rs`). `testdata/query-examples.json` has no parent or root id.
- `tr_id` is read as a term by seven call sites (D282): it keeps its word list. To drop it is a later schema (OPEN).

### 2. Tests, failing first

- `tests/pieces.rs` `schema13_keeps_no_terms_of_parent_and_root_ids`: first every answer that reads the two fields (`get_trace`, `trace_spans`, the export, `get_span`, the trace list, the `root` join; traces with one root, with two spans with no parent, and with no span with no parent), then the segment files of both indexes: no terms for the two, the stored values and the column are there, `tr_id` still has one term per trace. **On schema 12 it failed**: `parent_span_id: (terms, column, stored)` was `(true, false, true)`. It passes on schema 13.
- `tests/pieces.rs` `schema12_rejected_per_index_and_open_api` (before: `schema11_...`) and `tests/scores.rs` `old_scores_stay_valid`: a payload of schema 12 in one index is refused by a writer, a read-only store and `open_on`.
- A mistake of this change, caught by the server suite after the rebase: `crates/server/tests/compat.rs` `newer_fixture` had a copy of the build's number, still 12, and `a_server_refuses_a_store_of_a_later_build_and_changes_nothing` FAILED (the server named 13, the test looked for 12). The test now reads the number from the record of a new store (`this_build`); no copy is left in that file.
- The door between two real builds (`results/schema13/door.sh` -> `door.txt`): the schema-13 build refuses the store `v12-clean`, and the schema-12 build (`b001f2a`) refuses `v13-clean`, each as a writer and read-only; no byte of either store changed (68 files each).

### 3. Bytes of fresh loads

Each data set loaded with `magpie-bench ingest` (doc store `zstd9-b1048576`), pieces off and on, by the schema-12 build (`b001f2a`) and the schema-13 build; `disk::parts` right after the load. Bytes are the file lengths of the whole store (both indexes and the write log). The rows `-one` are the same loads with the variant `zstd9-b1048576-one`: both indexes merged into one segment after the load, so the two builds have the same segments.

| set | pieces | schema 12 (main b001f2a) | schema 13 | saved | % | parent_span_id terms in 12 | tr_root_span_id terms in 12 | saved minus the two | the two in 13 | segments (spans, traces) | same docs |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|
| small | off | 517,879,516 | 513,268,817 | 4,610,699 | 0.89% | 2,689,450 | 1,931,124 | -9,875 | 0 | [3, 3] -> [3, 3] | True |
| small | on | 514,417,132 | 509,786,590 | 4,630,542 | 0.9% | 2,689,450 | 1,931,124 | 9,968 | 0 | [3, 3] -> [3, 3] | True |
| heavy | off | 1,988,072,010 | 2,031,447,864 | -43,375,854 | -2.182% | 316,928 | 195,594 | -43,888,376 | 0 | [8, 1] -> [15, 1] | True |
| heavy | on | 1,232,606,430 | 1,202,995,374 | 29,611,056 | 2.402% | 318,729 | 195,562 | 29,096,765 | 0 | [15, 1] -> [8, 1] | True |
| heavy | off-one | 1,939,046,690 | 1,938,536,421 | 510,269 | 0.026% | 319,953 | 195,562 | -5,246 | 0 | [1, 1] -> [1, 1] | True |
| heavy | on-one | 1,150,775,555 | 1,150,232,338 | 543,217 | 0.047% | 319,935 | 195,562 | 27,720 | 0 | [1, 1] -> [1, 1] | True |
| real-wildchat | off | 588,201,266 | 582,684,955 | 5,516,311 | 0.938% | 2,936,278 | 2,576,642 | 3,391 | 0 | [7, 6] -> [7, 6] | True |
| real-wildchat | on | 578,924,423 | 573,431,902 | 5,492,521 | 0.949% | 2,936,278 | 2,576,770 | -20,527 | 0 | [7, 6] -> [7, 6] | True |

- **The bytes saved are the bytes of the two word lists**: "saved minus the two" is between -20,527 and +27,720 bytes in every row with the same segments in both builds (at most 0.004% of the store). The two fields' bytes in schema 12 are those F74 measured offline (2,689,450 and 1,931,124 on `small`).
- **`heavy` in plain loads is not a comparison**: the span index had 8 and 15 segments (pieces off) and 15 and 8 (pieces on), because of when the merges in the background ran. The totals then move by -2.2% and +2.4%, with opposite signs, and the moves are in the word lists, span lists and positions of the span index. The traces index had one segment in both builds: it is 196,034 bytes smaller (pieces off), against 195,594 bytes of `tr_root_span_id`. With one segment in each index (`-one`) `heavy` is 510,269 bytes (0.026%) smaller with pieces off and 543,217 bytes (0.047%) with pieces on: the bytes of the two fields, within 28 KB. On `heavy` the two word lists were small (0.5 MB): its ids are few against its long texts.
- **Against Quickwit on `small`** (F74's way: Quickwit's `du` of 477,106,176 bytes; its own file lengths are not measured, so the gap at file lengths is a floor): with pieces on, Magpie's file lengths are 509,786,590 bytes, 32,680,414 bytes over (37,310,956 before). Still a loss. The next steps (the span id's terms, W; F74) are the work of the disk plan of ANU-72, not of this change.

### 4. Answers

`query-checks.json` (`ledger.py`; ids, counts and hashes only): 12 loads (3 data sets, pieces off and on, two builds), **152 checks, all correct**: Q1 to Q8 on each load, and on `small` the extra load and Q12 to Q23, each query once. The 76 checks of schema 13 give the same counts as the 76 of schema 12. The `-one` loads were not asked (`NOQUERY=1`): the plain loads of the same data were.

### 5. Planted bugs: 7 of 7 caught

`plant.py` -> `planted-bugs.jsonl`: one bug at a time, the runs `door_unit`, `pieces`, `fixtures`, `previews`, `smoke`, `model_small` (the commands are in the file); the code without a bug passed all of them before the first bug and after the last.

| # | bug | caught by |
|---|---|---|
| 1 | the writer keeps the word list of `parent_span_id` (schema 12's option) | `pieces` (`schema13_keeps_no_terms_of_parent_and_root_ids`), `fixtures` (`a_later_build_keeps_the_release_fixtures`) |
| 2 | the writer keeps the word list of `tr_root_span_id` | `pieces` (the same test), `fixtures` |
| 3 | a query reads the dropped word list: the long preview finds the root span id in the terms of `tr_root_span_id`, not in its column | `pieces` (2 tests), `fixtures` (2), `previews` (7), `model_small` |
| 4 | the wrong field: `tr_id` loses its word list (it has readers) | `pieces` (6), `fixtures` (2), `previews` (8), `smoke` (11), `model_small` |
| 5 | the wrong part: `tr_root_span_id` keeps its terms and loses its column | `pieces` (6), `fixtures` (2), `previews` (9), `smoke` (12), `model_small` |
| 6 | the wrong part: `parent_span_id` keeps its terms and is not stored | `pieces` (2), `fixtures` (2), `smoke`, `model_small` |
| 7 | the schema changes and the number stays 12 | `door_unit` (`the_numbers_of_tantivy_and_of_the_store_change_together`), `pieces` (2), `fixtures` |

In the plant run `model_small` also failed with bug 1. Bug 1 changes nothing that `model_small` reads, so the same bug was run again with `model_small` alone: it passed (rc 0). That first failure is not a catch; its message was not kept (`plant.py` keeps only the names of failed tests). A failure of `model_small` that comes and goes on a busy machine is OPEN.

### 6. The release fixtures (D255)

A new `SCHEMA_VERSION` makes `a_later_build_keeps_the_release_fixtures` fail on purpose. By D255 (before release 1): `testdata/stores/v12-*` are removed, and `v13-clean`, `v13-damaged`, `v13-newer` are made by `make_the_fixtures` (the ignored test of `crates/core/tests/fixtures.rs`), 204 files with `SHA256SUMS`. No expected file was edited by hand. The expected answers of `clean` and `damaged` (`expected.jsonl`, `expected-traces.jsonl`) are the same bytes as those of `v12-*`; `seed.json` differs only in `"format": "v13"`. File lengths: `v13-clean` 141,343 bytes (`v12-clean` 142,820), `v13-damaged` 137,395 (138,742), `v13-newer` 98,883 (100,140).

**Suites** (on the rebased branch, one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`): `cargo test --release -p magpiedb` 365 passed, 0 failed, rc 0; with `--features pieces-default` 365 passed, 0 failed, rc 0 (both on `3a2ebe3`); `cargo test --release -p magpie-server` 113 passed, 0 failed, rc 0 (on the fix, `6908497`; the first run, on `3a2ebe3`, failed as above); Node 281 of 281, rc 0; Python 27 tests OK, rc 0; `bench/magpie/run.sh dev zstd9-b1048576` (a check of answers, `RESULTS` in a temp folder, its times are not results): 22 of 22 checks ok, rc 0.

**Limits.** One machine. One load per data set, build and mode; the loads have no upserts, deletes or big traces (the model test and the suites check those for answers, not for bytes). `real-swe-smith` was not loaded (F74 offline: 0.20% for the two). No time was measured. Quickwit's own file lengths are not measured.

## F82. Disk: Quickwit's real size measured, and a measured path to 5% under it on both data sets (research, not built)

**Status: MEASURED (bytes only), NOT BUILT. No time is claimed** (a shared machine; Quickwit ran with 1 CPU for a disk-only run). Date: 2026-12-04. Base: `main` at `5feeb1e` (component stores from `cef1f2c`). Research by an independent model (Codex, gpt-6-astra) in `/tmp`, with no repository edit; its report and the files that hold its numbers are copied to `results/disk-stage4/` (`report.md`, `summary.json`, `analysis.json`, `baseline-live.json`, `source.json`, `quickwit/*.json`, and the stage 2 probe `stage2-probe.md`). Hashes, counts and sizes only; no text of a data set.

**In plain words.** We never had Quickwit's real size; the old numbers were an emulation. Now we have it. On the live index files we are still bigger: 514 MB against 473 MB on `small`, 579 MB against 492 MB on real chats. On all files in the folder we are already much smaller (Quickwit keeps 268 MB of write log files), but on the bytes the disk really gives out (`du`) we are bigger too. The research found six changes that, measured one by one on real files, bring us to 417 MB and 465 MB: enough for 5% under Quickwit on both, with a thin margin on real chats (1.7 MB). None of the six is built as one product store yet, and query speed with them is not measured.

**The target (Quickwit 0.9.3, image `quickwit/quickwit@sha256:7c3f5061ea7c00921205c295833f152871d057ec1a9e4c9b1d36131dacc420bd`, the harness's `bench/quickwit/index.yaml` and `node.yaml`, measured with `bench/fair-disk.mjs rest`, contract `fair-disk-4`; source `results/disk-stage4/summary.json`, `quickwit/small.json`, `quickwit/real-wildchat.json`):**

| Bytes at rest | Quickwit small | Quickwit real-wildchat | Magpie small (main) | Magpie real-wildchat (main) |
|---|---:|---:|---:|---:|
| W, all file lengths | 741,000,989 | 759,982,226 | 514,412,247 | 578,951,388 |
| A, allocated (`du -sk`) | 487,120,896 | 504,152,064 | 552,792,064 | 613,429,248 |
| L, live index files | 472,542,441 | 491,523,679 | 514,354,618 | 578,890,902 |
| 5% under Quickwit L | 448,915,318 | 466,947,495 | | |

- Document counts matched (809,982 / 454,445). Quickwit's W holds two preallocated write logs of 134,217,728 bytes each; they are sparse, so its A is smaller. Magpie's A is about 38 MB / 34 MB over its W: not explained yet (research started 2026-12-04).
- The old emulation (470,745,646 / 490,762,969) was close for `small` and is now replaced by these numbers.

**The measured path (sums of real, verified component files; `results/disk-stage4/report.md` sections 2, 3, 9; `analysis.json`):**

| Step | small | real-wildchat |
|---|---:|---:|
| Main today (W) | 514,404,102 | 578,921,381 |
| B: stage 2 (`.idx` + `.pos` in 16 KiB zstd 1 blocks) + the three id word lists dropped | 460,543,199 | 520,961,999 |
| + T: `.term` and `.fast` compressed, read through a cache of whole contiguous ranges | 447,937,853 | 505,350,145 |
| + I: exact span/trace id lookup through the existing string columns | 433,482,574 | 493,553,956 |
| + S: one shared word dictionary for `input`, `output`, `w_in`, `w_out` | 431,390,012 | 487,930,057 |
| + C: index blocks at zstd 19 instead of 1 | 426,359,104 | 483,653,982 |
| + D: stored documents rewritten at zstd 19 | **416,531,887** | **465,204,553** |
| Room under the 5% target | 32,383,431 | 1,742,942 |

- Every step kept the bytes it changes: blocks decoded and compared, every key and posting list of the id maps compared with the original index, all 40 rebuilt word dictionaries byte-identical, every stored document rewritten and compared. Q1 to Q8 plus phrase/contains checks gave the same answers on the parts that were tried in queries (66 answer hashes for T; 6 for D).
- Removing any one of the six families misses the real-chat target (report section 9 table).
- Rejected: the trace-hour "plain or pointer" choice saves 11,974,330 / 1,782,188 after B, and makes real chats 1,365,807 bytes BIGGER after T. Dropping positions breaks phrase search.
- B counts all three id word lists as dropped; schema 13 as built keeps `tr_id` (D282), so B is reached only with step I, which serves those lookups another way.

**Limits.** One machine; the steps are a layout calculation from measured files, not one combined store; new manifests and sidecar files are not counted (the 1.7 MB real-chat margin is thin for them); D was an offline rewrite that also repacked short blocks, so the product saving can be lower (being measured now); cold reads of T, the extra work of I and S, and the encode cost of C and D are not measured; no query speed is claimed against main or Quickwit.

**Next (2026-12-04).** Stage 2 is being built; D is being measured on the product path (real bytes and the write cost); A (`du`) is being researched; T, I and S wait for the search gates 4, 4c and 5 to merge, because they touch the same reading code.

## F83. Disk: why Magpie uses 34 to 38 MB more disk than its file lengths on macOS, and a fix that gives it back (research, not built)

**Status: MEASURED (bytes only), NOT BUILT. No time is claimed.** Date: 2026-12-04. Base: `main` at `5feeb1e`. Research by an independent model (Codex, gpt-6-astra) in `/tmp`, with no repository edit; its report, the fair-run snapshots and the probes are copied to `results/disk-alloc/` (`report.md`, `small.ingest.json`, `real-wildchat.ingest.json`, `*-prototype.ingest.json`, `*-prototype-queries.json`, `large-write-probe.json`, `apfs-probe.json`, `copy-probe.json`, `trim-dir.diff`, `privacy-audit.json`). Hashes, counts and sizes only.

**In plain words.** The disk gives a file more room than its length when the file grows by many small writes (APFS, this Mac). Our writer writes index files 8 KB at a time, so the room left over is 38 MB on `small` and 35 MB on real chats. A copy of the store does not have it. Growing a finished file by one byte and shrinking it back, before the store publishes it, gives the room back. This only changes what `du` shows (A); file lengths (W, L) stay the same. Alone it does not make us smaller than Quickwit on `du`.

**Measured with `bench/fair-disk.mjs rest` (contract `fair-disk-4`) on fresh loads from main (`results/disk-alloc/report.md` sections 1 and 6):**

| Store | W (file lengths) | A (`du -sk`) | L (live) | A − W |
|---|---:|---:|---:|---:|
| small, main | 514,416,088 | 552,656,896 | 514,358,459 | 38,240,808 |
| real-wildchat, main | 578,914,710 | 613,695,488 | 578,854,224 | 34,780,778 |
| small, prototype | 514,415,095 | 514,510,848 | 514,357,466 | 95,753 |
| real-wildchat, prototype | 578,911,965 | 579,121,152 | 578,851,479 | 209,187 |

- Where: live segment files, mostly `.idx` and `.pos`; the write log adds nothing; no preallocation call exists in Magpie (`dir.rs` `IndexDir::open_write` wraps the file in a default `BufWriter`).
- Without Magpie or Tantivy: a 67,730,162-byte file written in 8 KiB writes had A 84,172,800; in 64 KiB or 1 MiB writes, 67,731,456 (`large-write-probe.json`). The amount varied between trials.
- Closing, waiting, reopening and later commits did not give the room back. A same-length truncate gave back 0 bytes. `cp -R` gave back 38,137,856 / 34,566,144 bytes with every file hash equal.
- The prototype (`trim-dir.diff`): in `FileWriter::terminate_ref`, after the buffer flush and before the flush to disk, `set_len(len + 1)` then `set_len(len)`; macOS only. Both prototype stores passed Q1 to Q8 once.
- Against Quickwit's A (487,120,896 / 504,152,064, F82): main is 65.5 MB / 109.5 MB bigger; with the room given back, 27.4 MB / 75.0 MB bigger. The other disk steps of F82 are still needed.

**Limits.** One Mac, one APFS volume; Linux and other file systems not measured; the crash between the two length changes, power loss, speed, and other write paths (merges at a later time, S3) not measured. Never grow or shrink a file that is already published.

**Next (2026-12-04).** The stage 2 builder, which owns `dir.rs` now, adds the fix as its own commit with a test that fails first and the crash case.

## F84. Viewer v2: what the build puts into the binary, against v1

**Status: MEASURED (bytes only). No time is claimed: no load time was measured (the machine was not quiet, rule 2).** Date: 2026-12-04. Branch `t3/9e55aab4` (viewer v2, D-ui-1 to D-ui-7). Bytes are file lengths of `crates/server/viewer/` (the files that `build.rs` puts into the binary); the gzip column is `gzip -9 -c <file> | wc -c` and only says what a compressing proxy could send: `magpie-server` sends the files as they are (no `Content-Encoding`).

**In plain words.** The new viewer puts 1.1 MB into the server binary (v1: 47 KB). A browser loads 544 KB of script and 29 KB of style once, plus the fonts of the letters on the page, and keeps them (their names carry their hash, `immutable`). The page itself is checked on every load.

| What | Files | Bytes | gzip -9 |
|---|---:|---:|---:|
| Script (React 19.3, TanStack Router and Query, Motion 14, the app) | 1 | 544,109 | 170,833 |
| Style (Tailwind 4.3) | 1 | 29,122 | 6,285 |
| Fonts (Inter, Inter Tight, JetBrains Mono, variable; 7, 7 and 6 files, one per group of scripts) | 20 | 527,456 | |
| of them, the Latin files a page of Latin text loads (one per family) | 3 | 133,532 | |
| Page, icon, 3 OFL texts | 5 | 14,389 | |
| **All of viewer v2** | **27** | **1,115,076** | |
| All of v1 (`crates/server/ui/`: html, css, two mjs, svg; at `40d2831`) | 5 | 47,486 | |

Command: `pnpm --dir web/viewer build`, then `ls -l crates/server/viewer/ui/a` and the `gzip` above; v1: `git show 40d2831:crates/server/ui/<file> | wc -c`.

**Limits.** The size of the server binary before and after was not measured. No load time, no time to the first page, and no browser other than Chromium (Playwright 1.65, headless) were measured. A server behind a slow link sends 544 KB of script on the first visit: OPEN, precompressed files with `Content-Encoding` (gzip gives 31% of the bytes here).

## F85. Viewer: compressed answers and a smaller first script (D-ui-8)

**Status: MEASURED (bytes only). No time is claimed.** Date: 2026-12-04. Branch `t3/viewer-v2-dashboard`. Bytes are the file lengths of `crates/server/viewer/` after `pnpm --dir web/viewer build`; the `.br` (Brotli 11) and `.gz` (gzip 9) copies are made by that build with Node's zlib and are what the server sends (`tests/ui.rs` `the_answer_is_compressed_as_the_request_allows`; `e2e/viewer.mjs` decodes each copy from the real server).

**In plain words.** The first visit of the trace list now fetches about 269 KB instead of 707 KB: the server sends the files compressed, and the first script is 82 KB smaller (Motion's smaller part, and the pages of a trace and of sessions load later, when first opened).

| File | Before (F84) | Now | Brotli | gzip |
|---|---:|---:|---:|---:|
| First script (React DOM, TanStack Router and Query, Motion, the trace list) | 544,109 | 462,186 | 129,970 | 148,631 |
| Trace page (loads when a trace is first opened) | in the first script | 15,502 | 5,151 | 5,632 |
| Span detail (with the trace page or sessions) | in the first script | 12,258 | 4,243 | 4,711 |
| Sessions pages | in the first script | 7,269 | 2,261 | 2,501 |
| Style | 29,122 | 29,767 | 5,553 | 6,403 |
| Page (`index.html`) | 563 | 563 | 223 | 345 |
| The 3 Latin font files (no copies: woff2 is compressed) | 133,532 | 133,532 | | |
| **First visit of the trace list: page, script, style, 3 Latin fonts** | **707,326** | | **269,278** | **288,911** |
| All files in the binary, copies included | 1,115,076 (27 files) | 1,395,242 (50 files) | | |

How the script got smaller, measured with one chunk per package (a throwaway build): React DOM 210,032, Motion (`framer-motion`) 143,075, TanStack Router 70,524, the app 69,341, TanStack Query 34,856 + 11,151 (bytes, no compression). `LazyMotion` with `domAnimation` instead of the whole `motion` component: 544.6 kB to 492.6 kB (the tab line, the only layout animation, now slides in CSS: the same look); the trace and session pages split off: 492.6 kB to 462.2 kB. React DOM, the router and Query stay.

The "first visit" line is a sum of file lengths, not a transfer measured in a browser; which font files a page loads depends on its text (a page with letters outside Latin loads more). Chromium and Firefox took Brotli from the e2e server on `http://127.0.0.1`, WebKit took gzip (`e2e/viewer.mjs` logs it).

**Limits.** No time measured. The binary is 280,166 bytes bigger for the copies; the binary size itself was not measured.

**The build that ships (added after the re-check of `e934aff`, N6).** The table above is the build of commit `90b27f4`. The review fixes after it changed the build a little; the build of the commit that adds this paragraph (Node 24.11.0, the same command): first script 462,998 (Brotli 130,229, gzip 148,902), trace page 15,502, span detail 12,497, sessions 8,354, style 29,790 (Brotli 5,550, gzip 6,413), page 563 (Brotli 220, gzip 345); first visit of the trace list with the 3 Latin fonts 269,531 with Brotli, 289,192 with gzip; all 50 files 1,398,563.

## F86. Stats windows (D-ui-9): the work, counted, and what is still open

**Status: COUNTED (matches the engine counted, `stats::Work`), NO TIME, NO MEMORY.** Date: 2026-12-04. Branch `t3/viewer-v2-dashboard`. Source: the re-check of `e934aff` (`recheck-viewer.md`, Anurag's notes folder, not in this repo) and `crates/server/tests/stats.rs`.

**In plain words.** The summary strip reads the newest matching traces up to its cap. Its windows went back from the server's clock: for a store whose newest trace is old (an import, `scripts/demo.sh --real`), the first window that reached the data was long, and the engine counted every match in it. Now the windows go back from the newest trace of the store.

Counted matches for a cap of 100, a store of 300 matching traces (one a minute) with and without 3,000 more matches a year older, by the time of the clock after the newest trace (the re-check's test, on the store of `tests/stats.rs` `refund_store`):

| Clock after the newest trace | Windows from the clock (`e934aff`) | Windows from the newest trace |
|---|---:|---:|
| 0 | 128 / 128 | 128 / 128 |
| 1 hour | 196 / 196 | 128 / 128 |
| 1 day | 300 / 300 | 128 / 128 |
| 30 days | 300 / 300 | 128 / 128 |
| 400 days | 300 / 300 | 128 / 128 |
| 912 days | 300 / **3,300** | 128 / 128 |

The right column is the re-check's trial of the fix that this branch now has; `tests/stats.rs` `the_work_does_not_follow_the_clock` checks the 0, 1 hour, 1 day and 912 days rows (the same work with and without the old matches, and under 300) and failed with the windows from the clock.

**Limits and open points (Linear ANU-81).**
- Exactly `cap` matches: the reading stops when it has `cap` traces and a window is still to read, so it answers `complete: false`, `count: null` although it read every match (523 of 2,123 such cases in the re-check; every number right). With the real cap: a query with exactly 100,000 matches; the viewer then says "For the newest 100,000 of the 100,000 traces". Not fixed.
- The span bound makes cheap conditions joins: a span condition with a `from` is never answered from the trace summary (`crates/core/src/query.rs` `summary_fact`), so `model:`, `kind:` and the other summary terms become a span join over each window, and `root: {name}` a root join. One stats call with no time range makes 7 (oldest trace 1 hour old) to 26 (a trace at the epoch) calls of `find_traces`, plus 1. Not timed. The proposal: give the bound only to conditions that are joins already.
- WebKit's own mouse events are not checked anywhere: on macOS 26 Playwright's WebKit takes no real click, and CI (Linux) does not start at present (GitHub billing). The re-check found no covered target with a hit test before each of 19 clicks.

## F87. Schema 14: the postings and positions files are packed in blocks of 16 KiB, and segment files give back their allocation slack. `small` 9.0% and `real-wildchat` 8.4% fewer file bytes, 15% and 12% less allocated disk; every checked answer the same; the query speed NOT measured

**Status: BUILT on a branch, the query speed OPEN.** Date: 2026-12-04. Base: `main` at `3441602` (the loads, the planted bugs and the runs on `main` were made on `e0574f3`, schema 13, D282; `bd153b3`, `512b16c` and `3441602` changed no engine code, only docs, bench scripts and package metadata). Commits: `adb8e01` (the packed files, D-s2-1 to D-s2-9) and `bfa36db` (the release of the slack, D-s2-10). Stage 2 of the disk plan, after the offline stage-2 probe of 2026-12-04 (GO WITH LIMITS; the plan and the probe are kept outside the repo, `magpie-disk-beat-plan.md` and `magpie-disk-stage2-probe.md`), the stage-4 disk research (F82, its report sections 3, 9, 10) and the allocation research (F83). No timed query run: the machine was shared (load average 7 to 25, other agents' builds and tests); the speed gate of D-s2-8 is for the main session on a quiet machine (section 8). Result files: `results/stage2/`, `results/planted-bugs-stage2.jsonl`.

**In plain words.** Tantivy's word lists (`.idx`: which spans have a word) and word places (`.pos`) are kept on disk in blocks of 16 KiB, each packed with zstd level 1, with a checksum for each block and a table at the end of the file. Tantivy still reads its own bytes: a folder type of ours (`packed::Packed`) packs when Tantivy writes and unpacks when it reads. Every other file is as before. And every new segment file gives back, when it ends, the disk blocks that macOS kept past its end. A store of the format before (13) is refused at the door, as every format change is (no release yet).

### 1. The layout (version 1, little endian)

| part | bytes | what |
|---|---|---|
| head | 16 | `MAGPIEPK`, version 1, block size 16,384 |
| blocks | the stored lengths | one after another from byte 16; every block but the last holds 16,384 logical bytes |
| table | 12 per block | kind (0 raw, 1 zstd), stored length, CRC-32 of the logical block |
| tail | 52 | logical length, blocks, block bytes, CRC-32 of the table, block size, zstd level of the writer, version, CRC-32 of the tail, `MAGPIEPE` |

A block is zstd only when that saves more than 24 bytes. The level is a value of each file; a reader needs none (a zstd frame says how to unpack it), so a build with another `LEVEL` (one constant) writes files that every build reads (D-s2-9). The reader is general: `packs()` is the one list of the kinds packed (`.idx`, `.pos`), for the next stage (`.term`, `.fast` with a cache of whole ranges, the research's "T"; not built). The open of a file reads the tail and the table (one request on S3); the head is checked with the first read of block 0. One cache of 16 MiB per store keeps unpacked blocks (least recently used out first, counted in bytes); a read longer than 4 MiB and every read on a merge thread keep nothing, and a merge thread keeps the last block of each file it reads. Details: `crates/core/docs/agent-storage.md`, "Packed index files".

### 2. Bytes (file lengths; pieces on, `zstd9-b1048576`)

Loaded by `magpie-bench ingest` with `MAGPIE_BENCH_PIECES=1`, one load at a time: `main` at `e0574f3`, this branch (`66f4c69`: the product code of `adb8e01` + `bfa36db`; after it only tests, docs and the changelog changed, and the rebases on `bd153b3` and `512b16c` brought no engine change), and the same with `LEVEL = 19` (one line). W, A and L by `bench/fair-disk.mjs rest`; the kinds by `results/stage2/bytes.py`. Raw files: `results/stage2/bytes-small-real-wildchat.json`, `awl-small-real-wildchat.json`, `provenance.json` (commits, data hashes, load averages). Every load of a data set has the same segments (3 + 3 on `small`, 7 + 6 on `real-wildchat`) and the same span count (809,982; 454,445).

| data set | `main` (`e0574f3`, schema 13) | schema 14, level 1 | saved | schema 14, level 19 | saved more than level 1 | real Quickwit L (F82) |
|---|---:|---:|---:|---:|---:|---:|
| `small`, W (every file of both indexes) | 509,796,907 | 463,756,406 | 46,040,501 (9.03%) | 459,979,009 | 3,777,397 | |
| `small`, L (the files of the last commit) | 509,739,766 | 463,699,265 | 46,040,501 (9.03%) | 459,921,868 | 3,777,397 | 472,542,441 |
| `real-wildchat`, W (every file of both indexes) | 573,416,825 | 525,297,578 | 48,119,247 (8.39%) | 521,901,571 | 3,396,007 | |
| `real-wildchat`, L (the files of the last commit) | 573,356,827 | 525,237,580 | 48,119,247 (8.39%) | 521,841,573 | 3,396,007 | 491,523,679 |

Next to the real Quickwit (published split files, F82): `small` level 1 is 8,843,176 bytes (1.87%) under it, level 19 12,620,573 (2.67%) under; `real-wildchat` level 1 is 33,713,901 bytes (6.86%) over it, level 19 30,317,894 (6.17%) over. The 5% goal (448,915,318 / 466,947,495) needs the further steps of the stage-4 research (T, I, S, D); its "B: Stage 2 + schema 13" was 460,543,199 / 520,961,999 W (its own framing and loads), this build 463,756,406 / 525,297,578.

Per kind (both indexes; the other kinds are not changed by this format, their small differences are of the loads):

| data set | kind | `main` | level 1 on disk | logical (Tantivy's bytes) | raw / zstd blocks | head, table, tail | level 19 on disk |
|---|---|---:|---:|---:|---:|---:|---:|
| `small` | `.idx` | 177,757,224 | 136,413,745 | 177,753,693 | 3 / 10,850 | 130,644 | 134,881,096 |
| `small` | `.pos` | 76,405,871 | 71,715,056 | 76,405,871 | 0 / 4,667 | 56,412 | 69,465,563 |
| `real-wildchat` | `.idx` | 127,082,215 | 91,858,345 | 127,081,657 | 0 / 7,763 | 94,040 | 89,747,442 |
| `real-wildchat` | `.pos` | 133,158,673 | 120,265,838 | 133,158,673 | 0 / 8,136 | 98,516 | 118,977,690 |

The probe projected 46,380,788 / 48,134,847 bytes for this layout (on schema 12); measured on schema 13: 46,040,501 / 48,119,247. Level 19 on the same 16 KiB blocks saves 3,782,142 / 3,399,051 bytes more of `.idx` + `.pos` (the research's "C", 5,030,908 / 4,276,075, also packs its shared and term envelopes: another context). zstd: crate 0.14.5 with libzstd 1.6.0 (`zstd-sys 2.2.0`).

**The logical bytes are Tantivy's bytes.** A third reader of the layout, in Python (`results/stage2/logical.py`, `compression.zstd`, every check of the layout), unpacked every `.idx` and `.pos` of the level-1 and level-19 stores: every file of the SPAN index is byte for byte the file of `main` (`small` 3 of 3 `.idx` and 3 of 3 `.pos`, `real-wildchat` 7 of 7 and 7 of 7, at both levels), and so are the traces `.pos` files (`results/stage2/logical-small-real-wildchat.json`). The traces `.idx` files are not: two loads of the same data give other traces files also in `.term`, `.fast` and `.store`, which this format does not touch (the same segment sizes and deletes; seen on the loads before this change too), so that is the load, not the packing.

### 3. CPU of the loads (`/usr/bin/time -l`; counters of the load process)

`results/stage2/load-cpu-small-real-wildchat.json`. Instructions retired are the steady number: CPU seconds move with the other work on a shared machine (`main` small used more seconds than level 1).

| data set | build | user + sys CPU s | instructions retired | vs `main` (instructions) | wall s (not a result) |
|---|---|---:|---:|---:|---:|
| `small` | `main` | 89.22 | 613.9 G |  | 265 |
| `small` | level 1 | 79.63 | 633.0 G | +3.1% | 211 |
| `small` | level 19 | 131.58 | 1,279.9 G | +108.5% | 288 |
| `small` | level 1, first code (a merge unpacked a block for almost every read; fixed) | 190.01 | 1,662.9 G | +170.9% | 367 |
| `small` | level 19, first code (same) | 275.78 | 2,617.4 G | +326.4% | 439 |
| `real-wildchat` | `main` | 60.76 | 527.8 G |  | 78 |
| `real-wildchat` | level 1 | 60.66 | 552.8 G | +4.7% | 184 |
| `real-wildchat` | level 19 | 86.46 | 862.1 G | +63.3% | 218 |
| `real-wildchat` | level 1, first code (a merge unpacked a block for almost every read; fixed) | 144.63 | 1,335.7 G | +153.1% | 306 |
| `real-wildchat` | level 19, first code (same) | 188.39 | 1,804.5 G | +241.9% | 371 |

Level 1 costs 3.1% / 4.7% more instructions than `main` for a whole load (merges included). Level 19 costs 102% / 56% more instructions than level 1 (+65% / +43% CPU seconds), for 3.8 / 3.4 MB.

**Step C of F82 (the index blocks at zstd 19), decided (D-s2-11): level 1 stays the default.**

| data set | `.idx` + `.pos`, level 1 | level 19 | saved | live store (L), level 1 | level 19 | load CPU s, level 1 / 19 | load time s, level 1 / 19 (busy machine, re-run in the quiet window) |
|---|---:|---:|---:|---:|---:|---:|---:|
| `small` | 208,128,801 | 204,346,659 | 3,782,142 (0.8% of L) | 463,699,265 | 459,921,868 | 79.6 / 131.6 (+65%) | 211 / 288 (+37%) |
| `real-wildchat` | 212,124,183 | 208,725,132 | 3,399,051 (0.6% of L) | 525,237,580 | 521,841,573 | 60.7 / 86.5 (+43%) | 184 / 218 (+18%) |

The write cost is not acceptable for under 1% of the store (D213: the next bytes must not be paid at write time). And level 19 alone does not reach the bar of LAUNCH 15a (within about 5% of Quickwit) on `real-wildchat`: 521,841,573 against at most 516,099,862 (level 1: 525,237,580, 6.86% over Quickwit's 491,523,679); `small` is inside the bar at level 1 already (463,699,265, 1.87% under 472,542,441). The open way: a higher level only in the merges of old segments, paid once (the level is a value of each file, D-s2-9). The first code made merges slow: a merge reads, word after word, the lists of each word from the `.idx` and the `.pos` of each segment, and a thread that kept one last block unpacked a block for almost every read (a probe: 87,207 blocks, 1.4 GB, for 123,450 merge reads); with one block per file: 348 blocks for 904,448 reads (`a_merge_keeps_nothing_in_the_cache`, the planted bug `one-last-block`). It also changed which segments merged (other segment sizes at the end of the load).

### 4. Allocated disk (A) and the release of the slack (D-s2-10)

| data set | build | W | A | L | A − W |
|---|---|---:|---:|---:|---:|
| `small` | `main` (no release of slack) | 509,796,907 | 545,689,600 | 509,739,766 | 35,892,693 |
| `small` | schema 14, first code, no release of slack (other segments: the slow merges) | 464,073,053 | 471,601,152 | 464,015,911 | 7,528,099 |
| `small` | schema 14 + release of slack, level 1 | 463,756,406 | 463,863,808 | 463,699,265 | 107,402 |
| `small` | the same, level 19 | 459,979,009 | 460,087,296 | 459,921,868 | 108,287 |
| `real-wildchat` | `main` (no release of slack) | 573,416,825 | 600,330,240 | 573,356,827 | 26,913,415 |
| `real-wildchat` | schema 14, first code, no release of slack (other segments: the slow merges) | 525,308,177 | 550,592,512 | 525,248,179 | 25,284,335 |
| `real-wildchat` | schema 14 + release of slack, level 1 | 525,297,578 | 525,533,184 | 525,237,580 | 235,606 |
| `real-wildchat` | the same, level 19 | 521,901,571 | 522,137,600 | 521,841,573 | 236,029 |

With the release of the slack, A − W fell from 35,892,693 / 26,913,415 bytes (`main`) to 107,402 / 235,606, and A from 545,689,600 / 600,330,240 to 463,863,808 / 525,533,184 (81,825,792 / 74,797,056 less: 15.0% / 12.5%). The allocation research (F83) measured 38,240,808 / 34,780,778 bytes of slack on `main` at `5feeb1e`, and 95,753 / 209,187 with its scratch prototype: the same mechanism. How much slack APFS leaves varies from run to run (a probe of three files growing together by writes of 1,000 bytes: 4 KiB to 0.96 MB per file), so the test holds 8 MiB past the end on purpose (`F_PREALLOCATE`). The change grows and shrinks only a new file, before any `meta.json` names it; no published file is changed. A crash between the two changes leaves a file one byte longer that no commit names: `a_file_left_one_byte_longer_by_a_crash_is_never_read_and_goes` (every kind of segment file in that state: a read-only open does not read it and gives the answers of the data; the next writer open deletes it, `store::remove_unfinished`). The cost (a `metadata` call and two `set_len` per segment file) is not timed.

### 5. Same answers

- Q1 to Q8 of the bench (`magpie-bench query`, `MAGPIE_BENCH_RUNS=1`): 8 of 8 right on all six stores (`main`, level 1, level 19 × `small`, `real-wildchat`).
- The release fixtures made again (D-s2-7): `expected.jsonl` and `expected-traces.jsonl` of `v14-clean` and `v14-damaged` are byte for byte those of `v13-*`.
- Main's real `v13-clean` fixture against this build (once, not committed): a writer, a read-only open and `open_on` each refuse it with both numbers; no byte changed.
- The suites, the bench checks and the crash tests: section 7.

### 6. Tests, each seen to fail first

`crates/core/tests/packed.rs` and the test of `dir.rs` were run on `main` at `e0574f3` (copied in; `results/stage2/red-on-main.txt`):

| Test | On `main` | Now |
|---|---|---|
| `every_postings_file_is_packed_and_reads_back` (every `.idx`/`.pos` of a store after 12 commits and merges read by the test's own reader of the layout, the logical bytes a whole Tantivy file with its own checksum; answers through a writer, a read-only open and `open_on`; `disk_bytes` of `open_on` counts bytes on disk; merges ran on Tantivy's merge threads) | FAILED: `...idx: not a packed file of the layout: head` (the answers before it right) | passes |
| `a_replay_writes_packed_files` (a crash copy with 600 spans only in the log) | FAILED: the same | passes |
| `damage_is_an_error_never_another_answer` (one bit at 9 places of the largest `.idx`, and a cut of one byte; 1,205 queries each: every word alone, every word with a partner word, 5 phrases; writer and read-only) | FAILED: `byte 43260 of 216305, read_only true: another answer` (and more): main gives a WRONG ANSWER with no error | passes: every damage is an error that names the file, or the answer of the data |
| `an_ended_segment_file_gives_back_its_slack` (`dir.rs`) | FAILED: `s.term: 13209600 bytes allocated for 4194000 bytes of file` | passes |
| `a_store_of_schema_13_is_refused_and_not_changed` | not a test of `main` (it unpacks a store of this build) | passes: every way to open refuses a store of plain files with 13 in its record and payloads, names both numbers, changes no byte; a store with 14 and plain files is refused at its first read |
| `a_file_left_one_byte_longer_by_a_crash_is_never_read_and_goes` | passes (a control: `main` already deletes unpublished files) | passes |
| `a_merge_through_open_index_writes_packed_files`, `the_cache_of_a_store_keeps_its_budget` | call new functions; shown red by planted bugs | pass |

`src/packed.rs` has 11 unit tests of the layout alone: every range (empty, first and last byte, both sides of every block edge, across several blocks, the last short block, the whole file) of files of 0 to 7 blocks + 4,095 bytes, written in chunks of 1 byte to 1 MiB with a flush after each; only `.idx` and `.pos` packed; 103 damages (head, table, tail, every block raw and zstd at three places, cuts, a byte more, kinds swapped and lengths moved with the checksums made again), each an error and never other bytes or a panic, the table and tail damages refused by the open; a raw block changed on disk after a good read, an error at the next read (single and multi-block reads; added after the review); a tail that says one logical byte more than its blocks hold, with its own checksum made again, an error (added after the review); a file of level 19 read alike, a level zstd does not have refused; a file made again with the same name; a write after the end; the cache budget, its refusal of long reads, the blocks of a closed file; a merge thread keeps nothing and unpacks each block of two files read in turn once.

**After the review of `3441602..99fe729`** (MERGE AFTER FIXES, 0 blocker, 2 major; the report is kept outside the repo, `review-stage2.md`). Each fix with a test that failed first on `99fe729` (logs `~/magpie-work-notes/2026-12-04/stage2-review-logs/red-*.log`, not results):

| Finding | Test | On `99fe729` | Now (`f4a12d1`) |
|---|---|---|---|
| Major 1: a raw block was checked once and then trusted; a later read fetched its bytes again unchecked | `packed.rs` `a_raw_block_changed_after_a_read_is_an_error` (mmap file, one byte of a raw block changed after a good read; reads of that block, of three blocks, of two blocks) | FAILED: `one block: a read after the change gave bytes (the same bytes: false)` | passes: every read of raw blocks reads them once, checks each, and gives back a slice of those bytes |
| Major 2: `internals::open_index` asked no door | `tests/packed.rs` `a_store_of_schema_13_is_refused_and_not_changed`, `tests/fixtures.rs` `every_open_refuses_the_newer_fixture_and_changes_no_byte` (both now with `open_index` of the store folder and of `traces/`) | FAILED: `open_index of the store folder opened a store of schema 13`; the newer fixture: `open_index of the store folder opened it`, `open_index of traces/ opened it` | passes: it asks `door::look` of the store folder first; `disk::merge_one` takes the writer lock |
| Backlog: the check of the unpacked length had no test | `packed.rs` `a_logical_length_longer_than_the_blocks_is_an_error` | passes (the check was right); FAILS with the check taken out (the planted bug `unpack-length-unchecked`) | passes |
| Re-check of `99fe729..a161ab7` (major): a read of the folder that gives fewer bytes than asked (the S3 reader joins the blocks of its disk cache that it finds, so a cut cache file gives a short read with no error) made the check of a raw block slice past the end: a PANIC | `packed.rs` `a_short_read_is_an_error_not_a_panic` (a folder whose reads are short past a chosen byte: a raw block, a range over raw and zstd blocks, a zstd block, the head with the first read of block 0, the table at the open) | FAILED on `a161ab7`'s `packed.rs`: `packed.rs:571: range end index 16384 out of range for slice of length 16383` | passes: every read under a packed file (blocks, head, table, tail) gives exactly the bytes asked for or an error that names the file (`read_exact`) |

**Planted bugs: 32 of 32 caught** (`results/planted-bugs-stage2.jsonl`, by `results/stage2/plant.py`, one at a time in one scratch worktree, each with a rebuild; 22 on the first stage-2 code (`c97b199`), 7 again on `6e5f357` after the two changes they touch, and 6 on `f4a12d1`, the fixes of the review; `c97b199` and `6e5f357` are commits of this branch before its last rebases: the product code of `6e5f357` is that of `adb8e01`). Caught: block edges in the writer and the reader, the raw/zstd flag swapped in the writer and in the reader, no block checksum (raw, zstd), raw blocks checked by the first reads only and then trusted (the first code), no tail or table checksum, no head magic, the first read of block 0 a wrong slice, the cache giving another block or another file's block, the budget not charged, long reads kept, a closed file's blocks kept, a flush that ends a block, zstd kept when it is longer, a stale file for a name made again, a run of raw blocks one byte late, positions not packed, the writer without the packed folder, a tool's merge without it, `internals::open_index` without the door, the door asked of `traces/` instead of the store folder, `disk_bytes` of `open_on` by logical length, merge reads kept in the cache, no last block per thread, one last block for all files, the level not stored, the number not raised, and the check of the unpacked length of a zstd block. That last one was NOT caught before the review: the block checksum does not cover it (a tail that says one logical byte more unpacks to bytes with the right checksum, and the read then slices past the end); `a_logical_length_longer_than_the_blocks_is_an_error` catches it now. The first run also found a test that could not fail (`a_file_made_again_with_the_same_name_is_read_again` wrote two files with the same bytes), fixed and caught in the second run.

### 7. Suites (at the commits on `bd153b3`, before the last rebase, which changed only package metadata; one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`, `--no-fail-fast`, each through the shared slot wrapper of the laptop)

Logs: `~/magpie-work-notes/2026-12-04/stage2-logs/` (not results; the counts below are from them).

| Suite | Exit | Result |
|---|---|---|
| `cargo check --workspace --all-targets` | 0 | only the old warning (`load.rs` `publish`) |
| `cargo test --release -p magpiedb` | 0 | 381 passed, 0 failed, 23 ignored |
| the same with `--features pieces-default` | 0 | 381 passed, 0 failed, 23 ignored |
| `cargo test --release -p magpie-server` | 0 | 113 passed, 0 failed, 14 ignored |
| the same with `--features magpiedb/pieces-default` | 0 | 113 passed, 0 failed, 14 ignored |
| `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` (MinIO 2025-10-15) | 0 | 13 passed, 0 failed (none skipped) |
| `magpie-stress crash --durability disk --n 20 --pieces` | 0 | pass: 20 kills, 159 acknowledged writes, 0 lost (`results/stress-crash-stage2-disk-pieces.json`) |
| `magpie-stress crash --durability os --n 20 --pieces` | 0 | pass: 20 kills, 225 acknowledged writes, 0 lost (`results/stress-crash-stage2-os-pieces.json`) |
| `magpie-stress crash --durability os --n 20` | 0 | pass: 20 kills, 221 acknowledged writes, 0 lost (`results/stress-crash-stage2-os.json`) |
| `bench/magpie/run.sh dev zstd9-b1048576` | 0 | 22 of 22 checks right |
| the same with `PIECES=1` | 0 | 22 of 22 |
| `bench/magpie/run.sh dev zstd9-b1048576 live` | 0 | 12 of 12 |
| the same with `PIECES=1` | 0 | 12 of 12 |

After the rebase on `512b16c` (package metadata only) again, at the head of this branch then (`673c34c`; the last rebase, on `3441602`, brought only docs and GitHub templates): `cargo check --workspace --all-targets` rc 0, `cargo test --release -p magpiedb` rc 0 (381 passed, 0 failed, 23 ignored), `cargo test --release -p magpie-server` rc 0 (113 passed, 0 failed, 14 ignored). After the fixes of the review (`f4a12d1`), each through the shared slot wrapper (logs `~/magpie-work-notes/2026-12-04/stage2-review-logs/`): `cargo test --release -p magpiedb --lib --test packed --test fixtures` 97 + 7 + 5 passed; `cargo test --release -p magpiedb` rc 0 (383 passed, 0 failed, 23 ignored), the same with `--features pieces-default` rc 0 (383, 0, 23), `cargo test --release -p magpie-server` rc 0 (113, 0, 14), the S3 tests with MinIO rc 0 (13 passed, none skipped), and the planted bugs of the fixes 6 of 6. After the merge of `main` at `eeab3ab` (the fast search of gates 4, 4c, 5 and viewer v2) and the fix of the short reads (`0e03892`; logs `~/magpie-work-notes/2026-12-04/stage2-merge-logs/`): `cargo check --workspace --all-targets` rc 0, `cargo test --release -p magpiedb` rc 0 (433 passed, 0 failed, 26 ignored), the same with `--features pieces-default` rc 0 (433, 0, 26), `cargo test --release -p magpie-server` rc 0 (127, 0, 14), the S3 tests with MinIO rc 0 (13 passed, none skipped). The tests of the fast search that count heap bytes (`alloc*.rs`, `budget.rs`, `admission.rs`) and `cold_reads.rs` (it counts reads of `.fast` files only, which are not packed) pass with no change; `tests/fuel.rs` opens the store folder through `internals::open_index`. Not run: the Node and Python package tests (no query type or JSON shape changed; they build the same core). The same suites ran green once before the rebase on `bd153b3` too (core 381 and 381, server partly), on the commits of `e0574f3`.

### 8. Speed: NOT measured (the commands for the main session)

The probe's estimate (added CPU work, not a time): the worst cold query +5.3 ms (small Q3), repeats about 0. A point for the quiet run since the review: a raw block is now read and checksummed (CRC-32 of the whole block, 16 KiB) at EVERY read of it, also for a read of a few bytes; a zstd block only when it is unpacked (the cache then holds the checked bytes). Raw blocks were 3 of 15,520 blocks on `small` and 0 of 15,899 on `real-wildchat` (level 1, `results/stage2/bytes-small-real-wildchat.json`), so the cost should be small on these data sets, but it is not measured; incompressible text has more raw blocks. Not measured here: open, cold and warm per query, cache locks, assembly copies; merge and ingest time (only their CPU counters, section 3). Run on a quiet machine, AC power, nothing else running, one at a time:

```sh
# zsh, from the repo root of this branch; data/small and data/real-wildchat as in bench/AGENTS.md
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
git worktree add /tmp/s2-main e0574f3 && (cd /tmp/s2-main && cargo build --release -p magpie-bench)
cargo build --release -p magpie-bench                     # this branch
mkdir /tmp/s2; A=/tmp/s2-main/target/release/magpie-bench B=$PWD/target/release/magpie-bench
for P in small real-wildchat; do for X in A B; do       # loads: same data, pieces on (ingest_seconds is the write cost)
  MAGPIE_BENCH_PIECES=1 ${(P)X} ingest data/$P /tmp/s2/$X-$P zstd9-b1048576 && node bench/fair-disk.mjs rest /tmp/s2/$X-$P.ingest.json
done; done
n=0; for r in 1 2 3 4 5; do for P in small real-wildchat; do for X in A B B A; do   # rotated rounds, a new process each
  n=$((n+1)); sudo purge                                  # cold = the first run after the OS file cache is cleared
  MAGPIE_BENCH_PIECES=1 ${(P)X} query data/$P /tmp/s2/$X-$P zstd9-b1048576 $P /tmp/s2/q-$X-$P-$n.json
done; done; done
# per query: cold_ms (first run) and warm_ms (runs 2..8), and "Store open" in the note; compare A with B per query
# (median and spread over the 10 files of each arm). Also `extra` + `query-extra` (Q12..Q23) on small, and the
# phrase and contains queries of the probe (P1, C1, C2).
```

### 9. Limits

One machine (Apple M5, macOS, APFS), shared and busy: no time here is a result. Two data sets (`small` is made-up text; `real-wildchat` real chats). The release of the slack is for macOS only (other systems not measured), and only for segment files written through `IndexDir`: a tool's merge through `internals::open_index` writes through `MmapDirectory` and keeps its slack. Windows not built. The traces `.idx` cannot be compared across two loads (section 2). Stages T, I, S, D of the research are not done.

**Memory: the 16 MiB cache bounds the unpacked blocks it keeps, not the memory of the reads (to gate 6, memory budgets).** Bounds read from the code, not measured peaks; no out-of-memory and no lost write was seen.
- Two threads that miss the same block at once each unpack it: the block is allocated before the cache charges it, and the thread that loses keeps its own copy.
- A slice of one block that Tantivy keeps (the postings or the positions of a term, held by its `SegmentPostings` while a query runs) keeps the whole 16 KiB block alive after the cache let it go: one byte can cost 16 KiB, and a `contains` or `prefix` query of many words (up to 16,384) can hold many.
- A read over several blocks with a zstd block in it is a new buffer of its whole length (a copy), outside the budget.
- Each thread that reads keeps the last unpacked block of up to 64 files outside the cache: up to 1 MiB per thread (merge threads, and query threads after long reads), freed when replaced or when the thread ends.
- Every store has a cache of its own: at the server's default of 100 open tenants, the cached blocks alone can reach 1,600 MiB.
- The table of each open file, the keys of the cache and the zstd contexts are outside the budget too.

**The 64-file cliff.** The last block per thread covers 64 files. A merge that reads more than 64 packed files in turns (a merge of more than 32 segments: the bench's `merge_to_one` takes every segment at once) unpacks a block again for almost every read, as the first code did for every merge (section 3). The store's own merge rule joins few segments; the groups of a purge are not proven to stay under 32. More unpacking work, not a wrong answer.

**Short reads.** Every read under a packed file gives exactly the bytes asked for, or an error that names the file. The S3 reader itself still gives a short read, with no error, for a cut file of its disk cache; for the files that are not packed (`.term`, `.fast`, `.store`) Tantivy gets those short bytes as before this change (not changed here; on the list of ANU-81: the S3 reader should refuse or fetch again a cache file of the wrong length).

**What a check covers.** A raw block that a read gives back as a slice of the mmap is a view of the file: a change of the file AFTER the read, while Tantivy still holds that slice, is seen through it, as for every mmap file of Tantivy (`.term`, `.fast`, `.store`); the next read of the block checks it again (the S3 reader copies its bytes). A change of the zstd framing of a block that unpacks to the same bytes gives the right bytes, not an error: "never other bytes" holds, "every changed byte is an error" does not. An empty logical file has no read of block 0, so its head is never checked (Tantivy writes no empty file: every file ends with its footer).

## F-D322 (number at merge). A delete whose query is refused: the store goes on and opens again, and a later open gives what the first run gave

**Status: BUILT, TESTED** (`results/d322/`: `fail-first.sh` and its five outputs, `plant.py`; `results/planted-bugs-d322.jsonl`; `results/stress-crash-d322-pieces-disk.json`, `-os.json`). **No times**: nothing here is a time, and the machine was busy with other builders. Date: 2026-12-04. Base: `main` at `40d2831`. Branch `t3/deterministic-delete-replay`. Decisions D-322a to D-322e. The design, written before the code: `crates/core/docs/agent-storage.md`, "A delete whose query is refused".

**In plain words.** A delete by filter can name its traces by a text, for example "every trace with `x stop` in it". A text of two short pieces can match too many different words; the store then refuses the query (the word limit, 16,384 words in one segment). Before this change the store wrote the delete into its write log first and ran the query after. When the query was refused, the writer stopped for good, and every later start of the store read the same record, ran the same query, got the same refusal, and did not open. A normal call (a privacy delete on a large store) left a store that could not be opened. Now a refused delete is only an answer: the caller gets the error, nothing is deleted, the store goes on, and it opens. And a delete that a caller was told is refused is never run by a later start, even when the query would pass there.

### 1. The bug, seen to fail on `main`

The cause, on `main` at `40d2831`:

- `crates/core/src/store/delete.rs:136`: `self.plan_filter(tf, &mut Vec::new())?; // builds every query, runs none`. Line 140 then makes the record, and line 147 appends it.
- `crates/core/src/store/delete.rs:279`: the writer thread runs the query, `self.view.matching(what)?`, inside `Writer::delete_inner`. The word limit comes from Tantivy while the query runs (`regex_phrase_weight.rs:80`, "Phrase query exceeded max expansions") and is made an `Error::InvalidQuery` (`contains.rs` `limit_error`, `lib.rs` `From<TantivyError>`).
- `crates/core/src/store.rs:2690`: `self.delete_traces(&what, seq).inspect_err(|e| fail(&shared, e))`: the error fails the writer (D68), so every later write is refused.
- `crates/core/src/store.rs:3751`: `w.delete_traces(&what, seq)?` in the replay of `Store::open`: the record is applied again, the query is refused again, the open returns the error.

The reproduction is `a_refused_delete_by_filter_leaves_a_store_that_opens`, ported from `tests/limit.rs` of the branch `t3/gate-5` (ignored there) to `crates/core/tests/refused_delete.rs`. Its first run, on `main` (`results/d322/fail-first-main.txt`, exit 101):

```
a write after the refused delete: Err(Io(Custom { kind: Other, error: "the store's writer failed earlier: invalid query: text: the pieces of a `contains` or `prefix` text match more than 16384 different words in one segment. ..." }));
the open after it: Err(InvalidQuery("text: the pieces of a `contains` or `prefix` text match more than 16384 different words in one segment. ..."))
```

Then every test of the file that uses the real limit and the public calls only, on the engine of `main` (`results/d322/fail-first.sh`: a scratch worktree with `crates/core/src` of `40d2831` and the test file cut at the line "the test switch"; `on-main-the-tests.txt`, exit 101):

| test | on `main` at `40d2831` | on this branch |
|---|---|---|
| `a_refused_delete_by_filter_leaves_a_store_that_opens` | FAILED | ok |
| `a_filter_refused_at_the_call_puts_nothing_in_the_log` | FAILED | ok |
| `a_delete_refused_at_its_turn_is_an_answer_and_is_behind_a_commit` | FAILED | ok |
| `a_delete_in_the_log_that_is_refused_when_it_is_applied_again` | FAILED | ok |
| `a_process_killed_between_the_log_and_the_turn_opens_again` | FAILED | ok |
| `no_value_of_a_filter_fails_the_writer` (the control: it must pass on both) | ok | ok |

**A store that `main` wrote and could not open.** The build of `40d2831` made the store (`on-main-leave-the-store.txt`): one span of 17,000 different words committed, then the delete: it answered the `InvalidQuery`, the close answered "the store's writer failed earlier", and the record of the delete (number 2) stayed in the tail of the log behind commit 1. The build of `40d2831` does not open that folder (`on-main-open-the-store.txt`: `Error: InvalidQuery(..)`, exit 101). The build of this branch opens a copy of it (`this-branch-open-the-store.txt`, exit 0): `commits before the open (1, 1), records in the log [2]; after the open: 1 spans, traces ["t"], commits (2, 2)`. It then takes a write, commits, closes and opens again. The form of the write log did not change, so the record needs no conversion.

### 2. The design

The full text, with the four options that were weighed, is in `crates/core/docs/agent-storage.md`. In short:

- A delete has two parts on the writer thread. Part 1 finds the traces and only reads (`Writer::find`). Part 2 changes both indexes and commits (`Writer::delete_inner`). Only part 1 runs a query of the caller.
- An `Error::InvalidQuery` from part 1 is an outcome, `Deleted::Refused`: no document changed. The writer makes a commit that holds the number of the record, and only then is the caller answered with the error. The writer does not fail.
- `Store::open` calls the same function for a record of the log. A refused record changes nothing, is committed past, and the replay goes on.
- The call also runs the joins of the filter on the last commit before it makes the record: what is refused there is refused with nothing in the log. This is a first door only: the delete finds its traces at its turn, after the writes before it are committed, in other segments.
- Every other error of part 1 (a read that fails) and every error of part 2 fails the writer as before; the next open applies the record again.

Why a later open gives what the first run gave: the answer that a caller got is durable before the caller has it.

| the caller got | on disk when the call returns | a later open |
|---|---|---|
| `Ok`, something went | the delete, in a commit of both indexes (D253) | never applies the record |
| `Err(InvalidQuery)`, refused at the call | nothing: no record | has no record |
| `Err(InvalidQuery)`, refused at its turn | a commit with the number of the record; no document changed | never applies the record |
| `Ok`, nothing matched | the record, in the tail (D253) | applies it again: the records before it are applied and committed first, so the documents are those of the first run; a query that passes finds nothing again, a query that is refused changes nothing |
| no answer (the process stopped in the call) | the record, or nothing | applies it once, as a first run: the delete is done whole, or it is refused and changes nothing; the commit of that outcome holds the number of the record |

The case that the commit before the answer closes: the word limit depends on the segments (D320). A segment can lose words between the first run and an open (a merge takes the words of dead documents out). A record of a refused delete that an open applied again could then pass, and delete traces that the caller was told are still there.

### 3. Every write path that was checked

The question for each record of the log: can a value of a caller make its apply fail with an error that comes again at every replay?

| record (`wal::Op`) | made by | checked before the record | what its apply runs | found |
|---|---|---|---|---|
| `Spans` | `Store::add` (`write`, `upsert`) | `Span::check_depth`, then `prepare_spans` (`Fields::to_doc`, `Span::rules`) on the values as the record holds them (after `normalize`, `settle_cost` and the mask); the append comes after (`submit`) | `Writer::apply` (`add_document`); at the commit the summaries and the saved sums | nothing: the replay runs the same `prepare_spans` on the same values. The sums of a summary saturate at 64 bits (`trace.rs`), the saved sums have 128 bits; `Totals::apply` ("would go below zero") is a bug of the writer, not a value of a caller |
| `Scores` | `Store::write_scores` | `Score::normalized` and `Fields::score_to_doc`, before `submit` | `delete_term`, `add_document` | nothing: the replay runs `score_to_doc` on the normalized score |
| `DeleteTrace` | `Store::delete_trace` | nothing to check | two `delete_term` | nothing: no query |
| `DropBefore` | `Store::drop_before`, the retention timer | the cutoff is made a whole hour (`whole_hour`: no overflow) | `Writer::drop_inner`: range queries on columns | nothing: no query of a caller. The model test drops at `i64::MIN`, `i64::MIN + 1`, `-1` and `i64::MAX` (`Gen::cutoff`) |
| `Delete` by user, session, id list | `Store::delete_traces` | the id is not empty | `Writer::find`: term queries | nothing today: a term query has no limit. The rule of D-322a holds for them all the same (the tests with `testing::refuse_deletes` run every kind) |
| `Delete` by filter | `Store::delete_traces` | the depth, "not empty", every query built; NEW: the joins run on the last commit | `Writer::find`: the joins, then a query on the traces index | **THE BUG**: the word limit refuses a join. Fixed (D-322a to D-322d) |
| (no record) | `Store::purge_deleted` | | merges | no record: an open has nothing to apply |

`no_value_of_a_filter_fails_the_writer` looks for another error of that kind: 38 filters with values at the ends of their types (a score range of NaN and of infinity, times and totals at the ends of 64 bits, ranges the wrong way round, empty ids, a text of signs, a word too long to index, attribute values of every JSON type, `or` of nothing). Each answer is `Ok` or an `InvalidQuery`, and the store takes a write after each. On `main` too.

Not covered (D-322e, for the list of ANU-81): an error of a query that is not an `InvalidQuery` (Tantivy's `InternalError`, `SchemaError`) still fails the writer, and when it comes again at every replay the store does not open. No value of a caller is known to make one. The place to map such an error is `From<TantivyError>` (`lib.rs`). And a record that a LATER build refuses by a new rule of `Span::rules` or `Score::normalized` stops the open of that build (the upgrade design opens the tail with the new build before it publishes). A FILTER that a later build refuses is covered now: its record in a tail is a refused delete, and it changes nothing.

### 4. The tests

`crates/core/tests/refused_delete.rs` (9 tests, the child halves of two of them, and 2 tools that are ignored), one at a time (two of them start a child process):

- The real limit, public calls only (the six of the table above). A refusal at the call: the bytes of every file of `wal/` and the commit numbers of both indexes are the same before and after the call. A refusal at its turn: the span that puts a segment over the limit is accepted and not yet committed at the call; after the call a copy of the folder has both indexes at the number of the record and no record beyond it; with a log on disk, a log in the page cache and no log, and with pieces on. A refusal at a replay: the writer thread is held before the turn of the delete (`testing::HOLD`), and a copy of the folder at that moment holds the wide span, the delete and one more span in its tail; the copy opens, twice, with both spans; the same with a child process that is ended at that moment (an abort).
- With the test switch `testing::refuse_deletes` (the writer refuses a delete at its turn whose query passes whenever it runs): `a_delete_refused_at_its_turn_is_never_applied_by_a_later_open` (a copy of the folder made when the call returns is opened with no switch: the trace is there; then the same call, not refused, deletes it; every kind of delete), `a_stop_inside_the_commit_past_a_refused_delete` (a child aborts between the two commits of the commit past the record; `repair` takes the empty commit back, the record is applied as a first run, the trace goes whole; with no log the store is as before the call).
- With `testing::fail_deletes`: `a_read_that_fails_in_the_search_is_a_failure_and_the_next_open_does_the_delete` (the other side of the rule: the writer fails, and the next open does the delete).

`tests/model.rs`: `Cfg::refuse_pct` and the case `model_refused_deletes` (16 seeds; three operations in ten are a delete, half of those that reach the writer are refused there; the crash copies, torn logs and reopens after them have no switch, so a record of a refused delete that an open applied again would delete there). One run: 76 deletes refused at their turn (31 by user, 18 by session, 7 by id list, 20 by filter), 38 of them with a trace or a score to delete. Every other case has `refuse_pct: 0` and takes the same random numbers as before.

`stress/src/main.rs`: the crash test writes a trace of 17,000 different words in every ninth group (`wide_span`) and calls a delete that the real limit refuses in every third group (`Op::Refused`): the child must get an `InvalidQuery`, the model keeps every trace, and after each kill the store must open and hold the model.

### 5. Planted bugs: 10 of 10 caught

`results/d322/plant.py` in a scratch worktree of the branch (code `fc67ff4`; deleted after, with its build folder), one bug at a time; the unchanged code passed every run before the first bug and after the last. Rows: `results/planted-bugs-d322.jsonl`. The runs: `refused_delete` (the test file), `model_refused_deletes` (the model case), `compat` (`tests/compat.rs`, D253: a control, it has no refused delete and passed with every bug), and for bug 1 the crash test (6 kills).

| n | the planted bug | caught by |
|---|---|---|
| 1 | the rule of `main`: a query that is refused at its turn is a failure of the writer | `refused_delete` (5 tests), the model case, the crash test ("child exited by itself before the kill": its first refused delete ended the writer) |
| 2 | no commit past the record: the error is given, the record waits for a later commit | `refused_delete` (`..._is_behind_a_commit`, `..._is_never_applied_by_a_later_open`), the model case |
| 3 | a commit, but with the number of the record before | `refused_delete` (3 tests), the model case |
| 4 | the refusal is swallowed: the caller gets `Ok` with nothing deleted | `refused_delete` (3 tests), the model case |
| 5 | a refused delete goes on as a delete of no trace (a no-op that the caller is not told of) | `refused_delete` (3 tests), the model case |
| 6 | the check at the call is skipped (the line of `main`) | `refused_delete` (`a_filter_refused_at_the_call_puts_nothing_in_the_log`) |
| 7 | an open stops by a refused record, as on `main` | `refused_delete` (the copy of the folder, and the child that is ended) |
| 8 | an open ends its replay at a refused record: the records after it are not applied | `refused_delete` (the same two: the span behind the delete is missing) |
| 9 | the rule is for a filter only: a refused delete by user, session or id list fails the writer | `refused_delete` (2 tests), the model case |
| 10 | every error of the search is a refusal, also a read that failed | `refused_delete` (`a_read_that_fails_in_the_search_is_a_failure_and_the_next_open_does_the_delete`) |

What each net can see, said plainly. The model case catches the six bugs of the first run (1 to 5, 9). It cannot see bug 6 (it has no word limit), bugs 7 and 8 (no copy of the model has a refused record in its tail: the first run commits past it) and bug 10 (no read fails there). The crash test was run for bug 1 only; it cannot see a missing commit past the record (bug 2), because at the open the same segment refuses the record again. The test `a_stop_before_the_commit_past_a_refused_delete` was added after this run.

### 6. Suites

On the code of `01be6ef` (a clean tree), one after another, `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`, on a busy machine (the load was 15 to 85; from 16:04 on each run went through the shared slot wrapper). The laptop lost power at 14:33 and the first runs were lost with `/tmp`: these are the runs after it.

| suite | command | result |
|---|---|---|
| core | `cargo test --release -p magpiedb --no-fail-fast` | exit 0; 378 passed, 0 failed, 25 ignored (`main`: 365; 12 new in `tests/refused_delete.rs`, 1 new model case) |
| core, pieces | the same with `--features pieces-default` | exit 0; 378 passed, 0 failed, 25 ignored |
| server | `cargo test --release -p magpie-server --no-fail-fast` | exit 0; 114 passed, 0 failed, 14 ignored (`main`: 113; 1 new) |
| server, pieces | the same with `--features magpiedb/pieces-default` | exit 0; 114 passed, 0 failed, 14 ignored |
| crash test, disk | `cargo run --release -p magpie-stress -- crash --durability disk --n 20 --pieces --tag d322-pieces-disk` | exit 0; 20 kills, 262 acknowledged writes, 0 lost; 9 deletes refused by the word limit, 4 wide traces; 3 kills with a delete in flight, 1 between the two commits (`results/stress-crash-d322-pieces-disk.json`) |
| crash test, os | the same with `--durability os`, `--tag d322-pieces-os` | exit 0; 20 kills, 412 acknowledged writes, 0 lost; 15 deletes refused by the word limit, 5 wide traces; 9 kills with a delete in flight, 6 between the two commits (`results/stress-crash-d322-pieces-os.json`) |
| bench, a check of answers | `bench/magpie/run.sh dev zstd9-b1048576` (`RESULTS` in a temporary folder: its times are not results) | exit 0; 22 of 22 checks ok |

Not run: the Node and the Python suites (no public call and no JSON shape changed; their READMEs got one sentence).

### 7. Limits and open points

- No kill of the two crash runs came while a refused delete was in flight (`kills_with_one_in_flight`: 0 and 0). That moment is covered by the tests that hold the writer there and by the child that is ended there, not by the crash test.
- ONE failure of `model_refused_deletes` on the unchanged code, not explained: the first base run of the planted-bug runner. Its output was not kept (the runner keeps the output of a failed base run since then). The unchanged code then passed the case 18 times in a row (10 in a loop, 2 base runs of the runner, 6 in the suites before and after the power loss). The machine was very busy at that time. The counts of the case differ a little from run to run (the stores with a commit timer), so its floors are low on purpose.
- The check at the call runs the joins of a delete by filter two times. Not measured (no quiet machine). The safety does not need the check (D-322d).
- An error of a query that is not an `InvalidQuery` still fails the writer (D-322e). The fast search of gates 4c and 5 adds Tantivy `InternalError`s (`fast.rs`, `narrow.rs` of `t3/gate-5`): a delete by filter that meets one at its turn fails the writer, and if the error comes again at every replay the store does not open. For the list of ANU-81.
- At the merge of `t3/gate-5`: `tests/limit.rs` there holds the ignored copy of the reproduction (it can go), and the comment of its test `a_delete_by_filter_gives_the_error_of_the_limit` ("the writer of both stores fails") is no longer true; the test still passes.
- One machine (macOS, APFS). Synthetic text only: no result file holds text of a real data set.

## F-FULL (number at merge). A full disk: the store refuses new data before the disk is full, says so, and writes again by itself

**Status: BUILT, TESTED; not merged to `main`** (`results/disk-full/`: `probe.py` and `probe-before.txt`, `fail-first.sh`, `before-the-fix.txt`, `before-the-review-fixes.txt`, `plant.py`; `results/planted-bugs-disk-full.jsonl` and `results/planted-bugs-disk-full-first-round.jsonl`; `results/stress-crash-diskfull-pieces-disk.json`, `-os.json`, and `results/stress-crash-diskfull-main-pieces-disk.json`, `-os.json`). No times. Date: 2026-12-04 and 2026-12-05. Base: the branch of F-D322 at `22e20b3` (the same code path: "what happens when a write fails"). Branch `t3/disk-full-recovery`. A review by another model of `99dd8a2`: no blocker, three major faults, fixed (section 8). Since 2026-12-05 the branch holds `main` of `e2e8c47` (store number 14, F87): sections 6 and 7 name the code of each run. Decisions D-FULL-a to D-FULL-h. The design, written before the code and changed by the first runs: `crates/core/docs/agent-storage.md`, "A full disk". From the user review of 2026-12-04, findings F2 and F3.

**In plain words.** When the disk of a store got full, one write failed in the middle, and from then on the server refused every write and every delete until a person restarted it, also after the person had made room. The log said nothing and the health check said `ok`. And while the disk was still full, a restart did not work at all: no reads, and no way to delete data to make room. Now a store keeps a reserve of free space. Before the disk is full it refuses new spans with a clear answer (`503`, `DISK_FULL`), and everything else goes on in the reserve: queries, deletes, the retention, commits, a restart. The health check and the log say what is going on. When there is room again, writes pass again with no restart. And when the writer of a store fails all the same, the server opens the store again by itself, as a restart does.

### 1. Before: the two findings, seen

`results/disk-full/probe.py` runs the server binary on a 40 MB APFS disk image with a 14 MB filler file, as the review did (`probe-before.txt`: the build of `01be6ef`):

- 51 spans of 256 KB were accepted in 1.1 s. The 52nd: `503 io: an append to .../wal/00000000000000000001.log failed (No space left on device (os error 28)); a part of the record can be in the file`, with 856,064 bytes free.
- F2. With the filler gone (15.5 MB free) every write was still a `503` (`the store's writer failed earlier: ...`), 0, 2 and 4 s later, and so was a delete. `/healthz`: `ok`. The log: no line until the stop (`closing the store failed`). A count gave 0 of the 51 accepted spans: no commit had ended.
- What was on the disk then: 13.4 MB of write log, and 11.1 MB of segment files of a commit that had not ended (4.3 MB word lists, 3.7 MB stored spans, 1.9 MB positions, 1.1 MB span lists). So the accepted text needed about as much room again for its commit as it had in the log.
- F3. After the stop, with the rest of the disk taken by another file (1.3 MB free by `statvfs`): `magpie-server: cannot open store .../store: io: No space left on device (os error 28)`, exit 1. The open must apply the 13.4 MB of the log again and commit them: that needs room.
- A fact of the volume, measured on the way: a full APFS image still reports free space that no larger write gets (1.3 MB of 40 MB, 2.7 MB of 64 MB), while a new empty file, a rename and a write of 4 KB still work there.

The four tests of `crates/server/tests/disk_full.rs` that use no new flag, on the code before the fix (`results/disk-full/fail-first.sh`: `crates/core/src`, `crates/server/src` and `bindings` of `22e20b3` in a scratch worktree; `results/disk-full/before-the-fix.txt`): 4 of 4 FAIL, exit 101, each for the reason of the review.

| test | how it failed on the code before the fix |
|---|---|
| `a_full_disk_refuses_writes_and_the_server_writes_again_when_there_is_room` (F2) | `/healthz says "ok\n" while every write is refused` |
| `a_server_starts_on_a_full_disk_reads_and_writes_again_when_there_is_room` (F3) | `the server did not start on the full disk: ... cannot open store <mnt>/store: index: An error occurred in a thread: 'An index writer was killed..` |
| `a_delete_and_a_purge_make_room_on_a_full_disk` | `a delete on the full disk: 503 {"error":"io: the store's writer failed earlier: index: Internal error: 'No space left on device (os error 28)'"}` |
| `a_server_killed_while_its_disk_is_nearly_full_starts_with_every_accepted_span` | the first refused write is not `DISK_FULL`: `io: an append to <mnt>/store/wal/00000000000000000001.log failed (No space left on device (os error 28)); a part of the record can be in the file` |

On the code of this branch the same four pass (section 7).

### 2. The design, and the three things that the first runs on a real disk changed

The full text is in `crates/core/docs/agent-storage.md`. Two lines of defence:

1. **The reserve** (`Options::min_free_bytes`, `--min-free-mb`; `space.rs`). A store keeps free space on its volume: by default 5% of the volume, at least 16 MiB and at most 1 GiB. `write`, `upsert` and `write_scores` are refused BEFORE their record, with `DISK_FULL`, while the volume has less free space than: the reserve, 3 times the accepted bytes that no commit holds yet, the room of the merges that run, and 4 times the bytes of the write itself. The writer stays alive. Queries, commits, deletes, drops, the retention, the purge and an open with its replay go on, in the reserve. With room again the next write passes: nothing has to recover.
2. **The reopen** (`crates/server/src/local.rs`, `tenants.rs`). A writer that failed all the same (another program filled the volume, the reserve is off, any other failure) cannot go on: a part of a record can be in its log, and only `Store::open` knows how to go on from there. So its owner does what a restart does: `Store::close`, `Store::open`. Nothing is written to disk for a recovery, so a stop at any point of it is a stop of a server that is starting.

What the runs on a disk image changed in the design (each was a failed test first):

| what the first build did | what the run showed | the change |
|---|---|---|
| the reserve looked at free space only | 51 spans of 256 KB were accepted before one commit ended; the commit of what was accepted had no room, and the writer failed | the accepted bytes that no commit holds yet count (`pending`) |
| they counted one time | a commit ran out of room with 20.3 MB free and 16.2 MB waiting: 16.0 MB of text (words that are all different) had 19.7 MB of segment files by then (1.23 times), and the free space had gone down by 19.6 MB while the files grew by 17.1 MB (1.15 times, APFS) | they count 3 times (`COMMIT_ROOM`): more than 1.4 was measured for a commit that had not ended |
| merges were not counted | a merge writes its whole new segment before the old ones go | a merge starts only with room for 2 times the bytes of the segments it joins, and the merges that run count as waiting (`merge.rs` `Room`) |
| the server closed a failed store and opened it again at once | the open had no room and failed, and the store did not open read-only either: queries that answered before the try were refused after it | a store is closed for a new open only when the open has room (`space::open_room`); a failed store that stays open answers queries from its last commit |
| the read-only fall-back was a plain read-only open | an open for writing that fails for room in the commit of its replay leaves the store between its two commits, and such a store does not open read-only | the repair alone first (`internals::repair`: the half commit is taken back, the log is not applied), then the read-only open |
| the open removed unfinished segment files after it had made its index writers | on a volume with not one block free the open stopped before it came to them (11 MB of them on a volume of 40 MB), and Tantivy's lock file could not be made | `Store::open` removes them first, with no lock file |
| the default reserve was 5% of the volume | a full APFS image keeps free space that no larger write gets (1.3 MB of 40 MB, 2.7 MB of 64 MB), more than 5% leaves | at least 16 MiB |
| the log line came from the look of the next second | a time with refused writes that was shorter than a look left no line | the look runs first at the start, says "writes are taken again" in the look that opened the store, and counts the refused writes of a short time |

### 3. What a caller and an operator see now

On the same steps as section 1 (`crates/server/tests/disk_full.rs`, the real binary on APFS disk images):

- A write that has no room: `503` (gRPC `UNAVAILABLE`), `io: DISK_FULL: the volume of the store has N bytes free. The store keeps M bytes free (min_free_bytes) and P more for the commits and merges of what it has accepted: there is no room for this write. ...`. Nothing of it is in the write log.
- `/healthz`: `503 writes are refused: the disk is nearly full`, and `200 ok` again when there is room, with no write needed to end it. For a writer that failed: `503 writes are refused: the store cannot write`.
- The log, one line for each change: `the disk is nearly full: the volume of <dir> has N bytes free, and the store keeps M free (--min-free-mb). New spans and scores are refused (503). ...`, then `there is room on the disk again: writes are taken again.`; for a failed writer `the store cannot write: <why>. ...` and `the store is open for writing again: writes are taken again.`
- Queries answer the whole time. A delete of the older half of the traces and a purge run on the full disk and give room back; then spans are taken again (`a_delete_and_a_purge_make_room_on_a_full_disk`).
- With room again a small write passes at once (the reserve), or within the server's next look and the open (a failed writer). Every span that was answered `200` is there, also those that no commit held when the writer failed: the open applies the log again.
- A start on a full disk: with the reserve the store has no half commit and no long tail, and the server starts as a writer that refuses new data. In the hard case (no reserve; 13 MB of accepted writes in the log and no room to apply them) the server starts READ-ONLY, says so, answers queries from the last commit, and opens the store for writing by itself when there is room.

### 4. The tests

- `crates/core/src/space.rs` (4 unit tests): the default reserve, the rule with its three parts, `low_space`, `disk_full` by kind and by text; a volume that reports a size of 0 has no reserve (`a_volume_that_reports_no_size_has_no_reserve`, macOS); `the_room_of_an_open`: what an open for writing needs (two times the write log, and the reserve of the store, at least 1 MiB; section 8) and has (the free bytes and the segment files that no commit names), on a folder made by hand. `crates/core/src/merge.rs` `a_merge_with_no_room_does_not_start`: with room the rule gives the merges it gives without the look; a merge with no room does not start; what runs is told in bytes, from the call for the committed segments only.
- `crates/core/tests/disk_space.rs` (12 tests: the 7 here, the 4 of section 8, and the one of section 6). Five set the free space that a store sees (`testing::free_bytes`, `testing::FREE_BYTES`), so they run on every system: under the reserve new data is refused and nothing else (the write log is byte for byte the same after a refused write; commit, `delete_trace`, `delete_traces`, `drop_before`, `purge_deleted` and queries work; with a log on disk, in the page cache, and with no log); a store opens, applies its log and makes room under the reserve; an accepted write keeps room for its commit (in the queue, and in the index after the writer thread took it); under the reserve no merge starts (thirteen commits leave thirteen segments; with room the merges start at the next commit); the reserve as an option and every answer of `health`. Two fill a real disk image (macOS): the reserve keeps a store alive on a disk that fills (32 and 31 spans of 256 KB accepted on a volume of 40 MB with a reserve of 4 MiB in two runs; the commit of what was accepted has room; a delete of half and a purge make room; spans are taken again; nothing was closed or opened); and the hard case with the reserve off (the writer fails, a write with room again is still refused, the close says so, and the next open has all 40 accepted spans and writes again).
- `crates/server/tests/disk_full.rs` (9 tests, the real binary; macOS). The two tests of the review's steps and `a_delete_and_a_purge_make_room_on_a_full_disk` use no new flag. `a_writer_that_failed_on_a_full_disk_is_opened_again_by_the_server`, `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers` and `a_tenant_whose_writer_failed_on_a_full_disk_writes_again_when_there_is_room` use `--min-free-mb 0`: the hard case. `a_store_that_does_not_open_for_another_reason_still_stops_the_start`: a second server on the store of a first one ends with "another writer has this store open"; it does not start read-only next to it.
- Two kills (`SIGKILL`: no commit, no close). `a_server_killed_while_its_disk_is_nearly_full_starts_with_every_accepted_span` (default flags): the next start, on the disk as the kill left it, is a start for writing with every span that was answered `200`. `a_server_killed_after_its_writer_failed_and_killed_again_while_it_recovers_loses_no_accepted_span` (no reserve): a kill right after the writer failed, a start on the full disk that answers queries, then a second kill at some moment in the 2.5 s after there is room (while the server opens the store for writing; the moment is another one in each run), and the start after it has every accepted span.
- `crates/server/src/local.rs` and `tenants.rs` (1 unit test each, every system): a store that cannot write is NOT closed for an open that has no room (it still answers queries), and with room the same look, or the next request of the tenant, opens it again.
- A disk image goes when its test ends (also when the test fails); if the test process is ended first, a helper detaches the image after 15 minutes and ends.

### 5. A kill at the bad moment

- With the real binary on disk images (`crates/server/tests/disk_full.rs`). (1) With the reserve: the server is killed (`SIGKILL`) while it refuses writes on a disk that is nearly full; the next start, on the disk as the kill left it, is a start for writing, and a count gives every span that was answered `200`. (2) With no reserve: a kill right after the writer failed on the full disk (a part of a record can be in the log; files of a commit that did not end are on the disk); the server starts on the full disk and answers queries; then there is room, and a second kill comes at some moment in the next 2.5 s, while the server opens the store for writing by itself; the start after it has every span that was answered `200`, and takes a write.
- Why a recovery has no new crash state: a refused write is in no file; a recovery is `Store::close` and `Store::open` and writes nothing of its own; the open removes the segment files that no commit names by the rule it had (only earlier); the repair alone is the repair of every open, with nothing applied after it.
- The crash test of the store, with the reserve on by default (`cargo run --release -p magpie-stress -- crash --pieces --n 20`; the stores are on the volume of this laptop, far from full, so this run shows only that the normal path did not change): on the code of `14eeb14` (after the review fixes) `--durability disk` 20 kills, 326 acknowledged writes, 0 lost (`results/stress-crash-diskfull-pieces-disk.json`) and `--durability os` 20 kills, 391 acknowledged writes, 0 lost (`results/stress-crash-diskfull-pieces-os.json`); on the code of `b28bd66` (merged with `main` at `e2e8c47`: store number 14) `--durability disk` 20 kills, 144 acknowledged writes, 0 lost (`results/stress-crash-diskfull-main-pieces-disk.json`) and `--durability os` 20 kills, 326 acknowledged writes, 0 lost (`results/stress-crash-diskfull-main-pieces-os.json`). Exit 0 all four. (The first runs, on the code before the review fixes, had 260 and 476 acknowledged writes and 0 lost; the files of `14eeb14` took their place.)

### 6. Planted bugs: 37 of 37 caught on the merged code (the first whole run: 35 of 36)

`results/disk-full/plant.py` in a scratch worktree of the branch, one bug at a time: it replaces one piece of code, runs the runs of the bug, and puts the file back. The unchanged code passed every run before the first bug and after the last, in both runs. Each cargo step went through the slot wrapper of the machine. The runs: `core-unit` (the unit tests of `space.rs` and of the merge rule), `core` (`tests/disk_space.rs`), `server-unit` (the unit tests of the server), `server` (`crates/server/tests/disk_full.rs`, the real binary on disk images). A bug is caught by the first of its runs that has a failed test.

- **The first whole run**, on the code of `14eeb14` (after the review fixes, before the merge with `main`): 35 of 36 caught (`results/planted-bugs-disk-full-first-round.jsonl`). NOT caught: bug 21, "an open on a full disk does not remove the files of no commit first": its runs `server` and `core` passed with the bug in the code. The order counts on a volume with not one block free, where the lock file of Tantivy cannot be made (section 2); the store's own last writes do not leave a volume in that state in every run, and no test asked for it. So the claim of section 2 had no test that failed without it.
- **The test for it:** `an_open_removes_the_files_of_no_commit_before_it_makes_a_file` (`tests/disk_space.rs`, every system). A store with a commit gets one segment file that no commit names in each of its two indexes, and a folder at each name of a lock file of Tantivy (`.tantivy-meta.lock`, `.tantivy-writer.lock`), so no lock file can be made. The open must fail, and the two files must be gone. With the names free again the store opens with its two spans. One more bug with it (37: the first removal of an open takes the lock of Tantivy).
- **The run on the merged code**, `6c240c2` (`main` of `e2e8c47` merged in: store number 14): 37 of 37 caught (`results/planted-bugs-disk-full.jsonl`). The table is this run.

| n | the planted bug | caught by |
|---|---|---|
| 1 | no reserve for spans: `write` and `upsert` do not ask for room | `core`: `a_store_opens_and_makes_room_under_the_reserve`, `an_accepted_write_keeps_room_for_its_commit`, `the_reserve_keeps_a_store_alive_on_a_disk_that_fills`, `scores_must_count_their_text_and_pending_commit`, `the_reserve_is_an_option_and_health_says_every_state`, `the_room_of_a_write_is_never_less_than_its_record`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 2 | no reserve for scores | `core`: `scores_must_count_their_text_and_pending_commit`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 3 | a refused write is in the write log: the room is asked after the record is appended | `core`: `an_accepted_write_keeps_room_for_its_commit`, `the_reserve_keeps_a_store_alive_on_a_disk_that_fills`, `the_room_of_a_write_is_never_less_than_its_record`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 4 | the bytes that wait for their commit are not counted | `core`: `an_accepted_write_keeps_room_for_its_commit`, `the_reserve_keeps_a_store_alive_on_a_disk_that_fills`, `scores_must_count_their_text_and_pending_commit` |
| 5 | the bytes of the write itself are not counted | `core`: `an_accepted_write_keeps_room_for_its_commit`, `scores_must_count_their_text_and_pending_commit`, `the_room_of_a_write_is_never_less_than_its_record`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 6 | a delete is refused under the reserve too | `core`: `a_store_opens_and_makes_room_under_the_reserve`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 7 | `health` does not see a writer that failed | `core`: `a_write_on_a_full_disk_fails_the_writer_and_the_next_open_has_every_accepted_span`, `the_reserve_is_an_option_and_health_says_every_state` |
| 8 | `health` forgets the last refused write: a store that refuses writes says Ok | `core`: `an_accepted_write_keeps_room_for_its_commit`, `the_reserve_keeps_a_store_alive_on_a_disk_that_fills`, `scores_must_count_their_text_and_pending_commit`, `under_the_reserve_new_data_is_refused_and_nothing_else` |
| 9 | `disk_full` does not know the error of the system inside a wrapped error | `server`: `a_server_killed_after_its_writer_failed_and_killed_again_while_it_recovers_loses_no_accepted_span`, `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers` |
| 10 | `/healthz` always says ok | `server`: `a_full_disk_refuses_writes_and_the_server_writes_again_when_there_is_room`, `a_server_starts_on_a_full_disk_reads_and_writes_again_when_there_is_room`, `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers`, `a_tenant_whose_writer_failed_on_a_full_disk_writes_again_when_there_is_room`, `a_writer_that_failed_on_a_full_disk_is_opened_again_by_the_server` |
| 11 | the server never opens a failed store again | `server-unit`: `a_reopen_that_fails_leaves_the_store_read_only_and_the_next_one_writes`, `a_store_that_cannot_write_is_not_closed_for_an_open_that_has_no_room` |
| 12 | no read-only start: a store that does not open for writing stops the start, also on a full disk | `server`: `a_server_killed_after_its_writer_failed_and_killed_again_while_it_recovers_loses_no_accepted_span`, `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers` |
| 13 | a read-only start for every error: a second server starts next to the first one | `server`: `a_store_that_does_not_open_for_another_reason_still_stops_the_start` |
| 14 | a write on a store that is held read-only does not say why | `server`: `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers` |
| 15 | the log has no line when the store cannot write | `server`: `a_writer_that_failed_on_a_full_disk_is_opened_again_by_the_server` |
| 16 | the log has no line when the disk is nearly full | `server`: `a_server_starts_on_a_full_disk_reads_and_writes_again_when_there_is_room` |
| 17 | the store of a tenant whose writer failed is not opened again | `server-unit`: `a_failed_store_of_a_tenant_is_not_closed_for_an_open_that_has_no_room` |
| 18 | the bytes that the writer thread has handed to the index, and that are in no commit, are not counted | `core`: `an_accepted_write_keeps_room_for_its_commit`, `the_reserve_keeps_a_store_alive_on_a_disk_that_fills`, `scores_must_count_their_text_and_pending_commit` |
| 19 | a merge starts under the reserve: the store does not ask for its room | `core`: `under_the_reserve_no_merge_starts` |
| 20 | the merge rule does not look at the room on the disk | `core-unit`: `a_merge_that_has_ended_gives_its_room_back`, `a_merge_with_no_room_does_not_start` |
| 21 | an open on a full disk does not remove the files of no commit first | `core`: `an_open_removes_the_files_of_no_commit_before_it_makes_a_file` |
| 22 | the room of an open does not count the write log | `core-unit`: `the_room_of_an_open` |
| 23 | the room of an open does not count the segment files that the open removes | `core-unit`: `the_room_of_an_open` |
| 24 | the server closes a failed store for an open that has no room | `server-unit`: `a_store_that_cannot_write_is_not_closed_for_an_open_that_has_no_room` |
| 25 | the failed store of a tenant is closed for an open that has no room | `server-unit`: `a_failed_store_of_a_tenant_is_not_closed_for_an_open_that_has_no_room` |
| 26 | no repair before the read-only open: a store between its two commits is not opened read-only | `server`: `a_server_killed_after_its_writer_failed_and_killed_again_while_it_recovers_loses_no_accepted_span`, `a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers` |
| 27 | a store that is held read-only is never opened for writing again | `server-unit`: `a_reopen_that_fails_leaves_the_store_read_only_and_the_next_one_writes` |
| 28 | the close does not look one last time: a change of state in the last second has no log line | `server-unit`: `the_close_looks_one_last_time_and_opens_nothing` |
| 29 | no read-only fall-back after a reopen that failed while the server runs: the store is then not open at all | `server-unit`: `a_reopen_that_fails_leaves_the_store_read_only_and_the_next_one_writes` |
| 30 | M1: a merge that has ended keeps its room when Tantivy gives the rule no list (one segment is left, or none) | `core`: `a_finished_merge_must_give_back_its_room` |
| 31 | a merge that the rule starts is not counted while it runs | `core-unit`: `a_merge_that_has_ended_gives_its_room_back`, `a_merge_with_no_room_does_not_start` |
| 32 | M2: a score counts as 256 bytes for the reserve, whatever its texts hold | `core`: `scores_must_count_their_text_and_pending_commit` |
| 33 | M2: an accepted score counts as nothing until its commit | `core`: `scores_must_count_their_text_and_pending_commit` |
| 34 | M2: a score that the writer thread has handed to the index counts as nothing until its commit | `core`: `scores_must_count_their_text_and_pending_commit` |
| 35 | the room of a write of spans is not its record: a span with large attributes counts as 4 KB | `core`: `the_room_of_a_write_is_never_less_than_its_record` |
| 36 | M3: the reserve of an open is 5% of the volume, with no upper limit | `core`: `the_reopen_reserve_must_keep_the_default_cap` |
| 37 | the first removal of an open takes the lock of Tantivy: a file that must be made | `core`: `an_open_removes_the_files_of_no_commit_before_it_makes_a_file` |

### 7. The suites

Two codes. `14eeb14`: the branch after the review fixes, before the merge with `main`. `b28bd66`: the branch merged with `main` at `e2e8c47` (disk stage 2: store number 14, F87; the viewer). The merge had no conflict in code; the three conflicts were in docs. Each run went alone through the slot wrapper of the machine, with `nice -n 15`, `CARGO_BUILD_JOBS=4` and 2 test threads; other builders used the machine. No times.

| run | command | on `14eeb14` | on `b28bd66` (merged with `main`) |
|---|---|---|---|
| core | `cargo test --release -p magpiedb --no-fail-fast -- --test-threads=2` | exit 0; 395 passed, 0 failed, 25 ignored | exit 0; 463 passed, 0 failed, 28 ignored |
| core, pieces | the same with `--features pieces-default` | exit 101; 394 passed, 1 failed, 25 ignored: `crash_between_the_two_commits_of_a_drop_with_session_scores` of `tests/scores.rs` (below) | exit 0; 463 passed, 0 failed, 28 ignored |
| server | `cargo test --release -p magpie-server --no-fail-fast -- --test-threads=2` | exit 0; 127 passed, 0 failed, 14 ignored | exit 0; 141 passed, 0 failed, 14 ignored |
| server, pieces | the same with `--features magpiedb/pieces-default` | exit 0; 127 passed, 0 failed, 14 ignored | exit 0; 141 passed, 0 failed, 14 ignored |
| crash test, disk | `cargo run --release -p magpie-stress -- crash --durability disk --n 20 --pieces --tag diskfull-pieces-disk` (on `b28bd66`: `--tag diskfull-main-pieces-disk`) | exit 0; 20 kills, 326 acknowledged writes, 0 lost | exit 0; 20 kills, 144 acknowledged writes, 0 lost; 4 kills with a delete in flight, 2 between the two commits |
| crash test, os | the same with `--durability os` and the tag `-os` | exit 0; 20 kills, 391 acknowledged writes, 0 lost | exit 0; 20 kills, 326 acknowledged writes, 0 lost; 11 kills with a delete in flight, 5 between the two commits |
| every crate | `cargo check --workspace --all-targets` (the Node and the Python crates too) | exit 0 | exit 0 |
| bench, a check of answers | `bench/magpie/run.sh dev zstd9-b1048576`, and the same with `live` (`RESULTS` in another folder: its times are not results) | not run | exit 0 both; 22 of 22 and 12 of 12 checks ok |

The disk-image tests are in these suites and ran (macOS): the 9 of `crates/server/tests/disk_full.rs` and the 2 of `real_disk` in `tests/disk_space.rs`, with the packed files and the file writer of store number 14.

One test came after these runs (`6c240c2`, section 6; a test file and the script of the planted bugs, no code of the engine): `tests/disk_space.rs` then has 12 tests. On `6c240c2` the four runs of `plant.py` (the unit tests of `space.rs` and of the merge rule, `tests/disk_space.rs`, the unit tests of the server, `crates/server/tests/disk_full.rs`) passed on the unchanged code before the first planted bug and after the last. The whole suites were not run again on `6c240c2`.

**The one failure** (`tests/scores.rs`, a test of scores; no code of this change): `another writer has this store open (one store = one writer process)` at the second open of the test. A child process gets a copy of every open file of the test process from its start to its `exec`. The child of ANOTHER test of the file started while this test had its store open and held a copy of its writer lock for that moment. `main` had this fix for the tests that start no child (`together`); the three tests that start a child held nothing after their child. They now take the hold right after it, as `tests/references.rs` does (`b28bd66`). The failure is rare: on the merged code the three tests ran 80 times without the hold and 80 times with it (the test binary of each, `crash_between`, 2 test threads), 0 failures both. So the runs do not show the fix at work; the reading does: with the hold, no child of the file can start while one of these tests has a store open.

**What the merge changes for this work, by reading:** store number 14 keeps the names of the segment files and a plain `meta.json`, so the size of a segment (`merge::segment_bytes`), the files of no commit (`store::remove_unfinished`, `space::log_and_unfinished`) and the three write paths (`add`, `write_scores`, `delete_trace`) are as before. A segment file now gives back the blocks past its end when it ends (D-s2-10), so a commit takes fewer blocks than when the factor 3 was measured (section 2): the factor was NOT measured again on store number 14.

Not run: the Node and the Python suites (the two packages only pass the default of the new option on; no public call and no JSON shape changed); Linux.

### 8. The review of `99dd8a2` (2026-12-05): three fixes

A review of the branch at `99dd8a2` by another model found no blocker and three major faults in the reserve. Each was seen first. The four tests below ran on the code of `99dd8a2` with only the test file new (a scratch worktree; the command is in `docs/agents/commands.md`): 4 of 4 FAIL, exit 101 (`results/disk-full/before-the-review-fixes.txt`).

| finding | the test, and how it failed on `99dd8a2` | the cause | the fix |
|---|---|---|---|
| M1. A merge that has ended keeps its room | `a_finished_merge_must_give_back_its_room`: eight commits of one span each, the merge of each index ended with one segment, and the store still counted 144,574 and 94,656 bytes for merges (`pending [0, 0, 144574, 94656]`) | `merge.rs`: when the rule got an EMPTY list it kept the last number it knew. Tantivy 0.27 gives a rule no list when ONE segment with no deleted document is left (`segment_updater.rs`, `consider_merge_options`): the state after a merge of all segments. The number went only at the next commit of the store, and a store that refuses writes for that number makes no commit | the rule keeps the committed segments that its running merges hold (`CappedMerges::in_merge`). With no list it drops those that the commit no longer names: Tantivy writes the commit of a merge before it asks the rule. The same for an index with no segment left |
| M2. A score counts as 256 bytes | `scores_must_count_their_text_and_pending_commit`: a score with a comment of 1.1 MiB was accepted with 8 KiB above the reserve (`got Ok(1)`) | `store.rs`: the room of a score was `256 * n`, whatever its texts held; an accepted score counted as nothing in the queue and in the index | a score counts its texts plus 256 bytes (`score_bytes`), or its record in the write log when that is larger: for its room, in the queue, and in the index until its commit, as a span does |
| the same hole for spans (found with M2) | `the_room_of_a_write_is_never_less_than_its_record`: a span with 1 MiB of attributes was accepted with 64 KiB above the reserve (`got Ok(1)`) | a span counts its input, its output and its error; its record has its attributes and its events too | a write of spans asks for the room of its record when that is larger than its count |
| M3. The reopen asks for 5% of the volume | `the_reopen_reserve_must_keep_the_default_cap`: on the volume of this laptop (994,610,155,520 bytes) `open_room` asked for 49,730,507,776 bytes; the default reserve of a store there is 1,073,741,824 | `space.rs` `open_sum`: `min.max(total / 20)`, a guess for the free space that a volume keeps for itself, with no upper limit. A server waited for that room before it opened a failed store again; a restart of the same server asks for the reserve only | the reserve of the store (`Space::new`: the bytes that were asked for, or the default with its limits), at least 1 MiB: what a start asks for (`low_space`). The bytes of the write log count as before (2 times) |

What the fixes change for a caller: `write_scores` now waits when the queue to the writer thread is full (`max_queued_bytes`), as `write` does, and the bytes of scores count for the commit by size. Nothing else.

More tests: `a_merge_that_has_ended_gives_its_room_back` (`merge.rs`, the rule alone, asked as Tantivy asks): a merge is counted while it runs, also after a commit that leaves it no list; it is not counted when one segment is left, when the index is empty, and when it failed (its segments are given again); a merge of segments of no commit is not counted and changes nothing; `with_cap` keeps what runs. `the_room_of_an_open` (`space.rs`) has the new rule.

### 9. Limits

- One machine, macOS, APFS disk images of 40 to 96 MB. Not run: Linux (ext4, a tmpfs, a container volume), a quota (`EDQUOT`), a network file system. The factors of the rule (3 for a commit, 2 for a merge, 2 for an open) come from one measured case (16 MB of text of words that are all different) with a margin; a store with other data can need another factor. When the rule is too small, the writer fails for room and the second line holds (the server opens the store again); when it is too large, new data is refused earlier than needed.
- No times. The cost of the look at the free space in a write was not measured (one `statvfs` at most every 50 ms while the volume has two times the reserve, else one for each write call).
- The reserve is free space, not a file: another program on the volume can take it. A store on a volume of its own is the way to hold it.
- A running merge counts 2 times its bytes until it ends. When the free space at the start of a merge is between the reserve + 2 times and the reserve + about 3 times the bytes of that merge, new data is refused for the later part of the merge and passes when it ends. Not changed here; on the list (ANU-81): count a running merge one time.
- A purge writes segments again and can need more than the reserve: it then fails with its own error and changes nothing.
- A store that stopped between its two commits, on a volume with not one block free, opens in no way: the server starts with no store, every request is a `503` that says why, and it opens the store when there is room. Not tested with a disk image (the tests leave the volume as the store filled it).
- The read-only fall-back after a reopen that failed while the server runs (`Local::open_any`) has a unit test on every system (`local.rs`, `a_reopen_that_fails_leaves_the_store_read_only_and_the_next_one_writes`: the folders of the store cannot be written, so the open for writing fails); it has no test with the real binary on a disk image.
- Tantivy does not ask the merge rule after a merge that FAILED or did not start. The room of that merge is counted until the next commit of the store (a write, a delete, a drop, a purge) or a restart; until then a write needs that much more free space. Not seen in a run; on the list (ANU-81).
- The attributes and events of a span count for the room of its own write (its record), not for the bytes that wait for their commit (`queued`, `uncommitted_bytes`: those bound memory, and a change there changes when a bulk load commits, F21). The reserve is the margin for them. On the list (ANU-81).
- A merge of segments that no commit named when it started is counted from the next look of the rule that has a list; until their commit the room of that commit covers it.
- The review's fix M3 was tested on one volume size (994.6 GB) and by the numbers of `open_sum`; no server ran on a volume of 1 TiB that fills.
- With tenants the log says the state of all open stores together, from a look once a second: a time with refused writes that is shorter than a look leaves no line there (the one-store server counts the refused writes and says so, also in its last look at the stop). The lines of a tenant's store that failed and was opened again are written at the request that did it.
- A server with `--s3` as the writer is not opened again by itself. The Node and Python packages have the default reserve and the error `DISK_FULL`; they have no option for the reserve and no `health()` yet.
- No `statvfs` (Windows), or a volume that reports a size of 0: no reserve.
- The number of spans that a store takes before a disk is full is not the same in two runs (it depends on when the commits land): no test asserts it.

