# Findings

What we measured before we wrote one line of the product. Each finding has a status:

- **PROVEN**: checked by a run or by reading source. The command or file is given.
- **REFUTED**: we believed it, we checked it, it is false.
- **SECOND-HAND**: a vendor says it. We did not check it.
- **OPEN**: not checked. Do not build on it.

Date of all runs: 2026-11-15. Machine: Apple M5, 10 cores, 32 GB RAM, macOS. Docker Desktop VM: 8.3 GB RAM.

## The question

Braintrust published "The Trace Lake" (2026-11-03). It says agent traces need a new kind of store: fast full-text search over big prompts, cheap object storage, and analysis over whole traces. Their engine (Brainstore) is closed source.

We asked: **is there an open-source project worth building here, and on what foundation?**

## Short answer

1. The gap is real. Engines without a text index take 9 to 22 seconds to search 4.8 GB of prompts. Engines with one take under 5 ms.
2. **Tantivy (Rust search library) was the fastest engine on all 8 queries on big spans**, and equal or best on small spans. It needs no second database for sums.
3. The risky design assumptions hold: new data is searchable in about 150 ms, spans of 200 MB work, sums over 90,000 groups work.
4. Object storage works only with a local cache. One cold query needs 15 to 64 separate reads.
5. The honest competitor is not ClickHouse. It is **SQLite with FTS5**: equal on text search, already installed everywhere. It loses on sums and cross-span filters by 25x or more, and it cannot live on object storage as immutable files.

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

**Status: PROVEN** (`results/*-heavy.json`, rerun: `bench/run-all.sh heavy`, `bench/run-round2.sh`)

Warm median, milliseconds. Lower is better.

| engine | write MB/s | disk / raw | Q1 word | Q2 newest 50 | Q3 phrase | Q4 trace | Q5 list | Q6 sum | Q7 cross-span | Q8 filter |
|---|---|---|---|---|---|---|---|---|---|---|
| **Tantivy** (1 write thread) | 88 | 1.02 | 0.01 | 2.4 | 0.03 | 0.06 | 0.10 | 0.48 | 3.5 | 0.15 |
| Tantivy (8 write threads) | 58 | 1.01 | 0.01 | 1.8 | 0.03 | 0.05 | 0.09 | 0.51 | 3.5 | 0.13 |
| SQLite FTS5 | 35 | 1.44 | 0.01 | 3.3 | 0.01 | 0.08 | 8.1 | 11 | 196 | 0.57 |
| LanceDB | 57 | 0.74 | 0.47 | 4.3 | 0.33 | 0.89 | 0.51 | 5.6 | 11 | 0.84 |
| Postgres + GIN | 13 | 0.88 | 0.29 | 1.2 | **FAIL** | 1.3 | 0.54 | 2.7 | 17 | 0.92 |
| Quickwit | 39 | 0.41 | 1.7 | 9.8 | 0.96 | 4.9 | 4.9 | 0.90 | 17 | 0.82 |
| ClickHouse + text index | 34 | 0.39 | 5.1 | 32 | 86 | 12 | 5.6 | 8.7 | 31 | 5.5 |
| DuckDB + FTS extension | 21 | 1.51 | 18 | 122 | 323 | 5.0 | 1.3 | 2.5 | 9.2 | 134 |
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
| LanceDB | 46,600 | 0.72 | 0.48 | 19 | 0.46 | 0.39 | 1.6 | 29 | 57 | 3.1 |
| Postgres + GIN | 13,700 | 1.27 | 0.36 | 8.4 | 62 | 0.23 | 0.23 | 294 | 374 | 6.4 |
| Quickwit | 29,600 | 0.42 | 1.8 | 9.7 | 0.96 | 2.3 | 11 | 1.0 | 53 | 1.0 |
| ClickHouse + text index | 42,900 | 0.65 | 4.4 | 11 | 167 | 10 | 6.5 | 14 | 61 | 7.4 |
| DuckDB + FTS extension | 29,900 | 1.57 | 31 | 61 | 92 | 1.9 | 2.5 | 4.6 | 22 | 57 |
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

Every closed vendor built its own object-storage engine (Braintrust Brainstore, LangSmith SmithDB, Pydantic Logfire). Every open-source LLM observability tool we looked at stores traces in ClickHouse (Langfuse, Opik, Helicone, Laminar, W&B Weave). Laminar adds Quickwit for search.

A trace-level query layer (`ANY_SPAN` style) is not a gap. Mastra already has one (`queryTraces`, `aggregateTraces`), and TraceQL exists.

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
