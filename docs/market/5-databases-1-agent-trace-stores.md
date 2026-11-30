# 5.1 Databases and layers for agent traces

Research for ANU-68. Read date for public links: **2026-11-30**. The accompanying [thread CSV](5-databases-thread.csv) is copied unchanged. Its counts describe one thread, not market share; its text is a lead, not evidence. This report covers the trace-focused group and the idea rows only. No product, build or benchmark was run. A verdict describes the evidence read, not a certification of production readiness.

## Short summary

- NightsWatchDB is the closest named open trace database: one Rust process, OTLP, trace-aware storage and search. It explicitly says it is not production-ready. Its own index deduplicates repeated messages. Its phrase search verifies text after finding candidate words, and search misses buffered data. These are claims from its docs, not our tests.
- Quail is available as an MIT-licensed Python/Rust query and inference engine, but its published product is AI functions in SQL, not a trace storage engine. It may complement a store. Its documented install needs a supported CUDA GPU.
- Brainstore, SmithDB and Logfire's fusionfire show that real products invest in custom trace stores. They use multiple services or components and object storage; independent access to their storage engines was not established. Their numbers are vendor claims, not our comparisons.
- Zenith is another close rival: an alpha Rust trace server with Tantivy, SQL and an object-storage design. WispTraceDB is an embedded Go store; Farfield has object-backed history and a rebuildable phrase index. None has been compared on our data. IMBH is an embedded observability library; its text match is token containment without positions.
- The real-S3 path in this repo is **a prototype**, not a released object-store product. [S3 status](../S3.md) says correctness was checked on local MinIO and real S3 remains open.

## Self-hostable trace-store comparison

Read **2026-11-30**. “First seen” is the earliest dated public evidence read, not repository creation. “Not found” is not proof of absence. The dates and stars are snapshots, not adoption counts. Two-step means a query requiring conditions on two different spans of one trace; SQL alone does not prove the tested query works. All performance comparisons are **not tested**.

| Store | Language; built on | Embedded / server; license; status | First seen; last commit; stars | Phrases | Two-step | SQL | Delete | S3 | Auth |
|---|---|---|---|---|---|---|---|---|---|
| [NightsWatchDB](https://github.com/eKuG/NightsWatchDB) | Rust; Parquet, own index | Server; Apache-2.0; early | Created 2026-11-25; 2026-11-30; 0 | Yes | Not found | No | No trace delete | Planned | No |
| [IMBH](https://github.com/moriyoshi/imbh) | Rust; Parquet, Tantivy, DataFusion | Embedded, optional server; Apache-2.0; released | Created 2026-07-19; 2026-10-18; 6 | No ordered phrase in `matches` | Typed search: no; SQL not checked | Yes | Retention only | Not found | Not established |
| [Zenith](https://github.com/Polarityinc/zenith) | Rust; Tantivy, Arrow, object store | Server; Apache-2.0; alpha | Release May 13, year not rendered; 2026-06-03; 141 | Yes in FTS test | Not found | Yes | Public trace delete not found | Yes, design | JWT; optional HTTP TLS |
| [WispTraceDB](https://github.com/GuhaneshT/WispTraceDB) | Go; Pebble and own segments | Embedded; MIT; early | Not established; 2026-10-30; 1 | Not found | Not found | No full SQL | Span and trace | Not found | Application-owned |
| [Farfield](https://github.com/Farfield-Dev/farfield) | Go; object store, own index | Server and SDK; Apache-2.0; alpha | Release Aug 20, year not rendered; 2026-08-21; 0 | Yes | Not found | Not found | Not found | Yes | No production auth |
| [Pitot](https://github.com/labstack/pitot) | Go; Parquet, DuckDB | Server; Apache-2.0; alpha | Created 2025-12-15; 2026-11-25; 164 | Not established | SQL equivalence not tested | Yes | Not established | Not established | Yes |
| [Magpie](../PRODUCT.md) | Rust; Tantivy 0.27 | Embedded or server; Apache-2.0; private, unreleased | Not established; current branch varies; not public | Yes | Yes | No | Trace | Prototype | API keys and TLS |

The evidence for cells is in the linked repositories and the source-by-source tables below. For the Magpie row see also [server](../../crates/server/README.md), [Node](../../bindings/node/README.md), [S3 status](../S3.md) and [manifest](../../Cargo.toml). Dates for the three new leads use their public Atom feeds linked in their sections.

## Method and limits

I opened the public pages and repositories linked below. I searched the web for `agent trace database open source small embedded purpose built telemetry store`, and for the listed products and their architecture. This was not an exhaustive search. I attempted [one thread reply](https://x.com/i/status/2127031167648194969): X returned 403. The other thread replies were not independently read. A [Reddit discussion](https://www.reddit.com/r/PostgreSQL/comments/1q4hthh/benchmarking_paradedb_vs_elasticsearch/) was readable, but is outside this group's scope. GitHub metadata was read through its public API where available. Later API requests were rate-limited, so public release pages and commit feeds were used where possible; unavailable fields are marked not established. Star counts are snapshots, not usage counts. Complaint collection is incomplete: no representative counts can be inferred from a missing public complaint. No vendor result below has been reproduced here. Home-page notes use the text returned by the reader; image layout was not visually inspected.

For our side see [product status](../PRODUCT.md), [server](../../crates/server/README.md), [Node](../../bindings/node/README.md), [Python](../../bindings/python/README.md), and [S3 prototype](../S3.md). The current product is private and unreleased. It has one writer per store; server API keys and TLS; a Rust library, Node and Python bindings; text, cross-span trace filters and sums. There is no distributed writer, replication, or SQL in the documented API. Production S3 is not built.

## Closest public projects

### NightsWatchDB — early

**Pitch:** “A self-hosted database for OpenTelemetry data, built first for LLM and agent traces.” [README](https://github.com/eKuG/NightsWatchDB). Apache-2.0, Rust, a single process; the README explicitly says early development and not production-ready. The repository page showed 0 stars; creation and last commit dates are in the metadata table below. No paid service or pricing found. The page leads with a direct description and a status warning, followed by the design and a Docker command.

The [checkpoints](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md), [design](https://github.com/eKuG/NightsWatchDB/blob/main/docs/DESIGN.md) and [workspace manifest](https://github.com/eKuG/NightsWatchDB/blob/main/Cargo.toml) describe its own part format and inverted text index rather than Tantivy. The design names Parquet span and summary files, a trace index, and separate piece and text-index files; the [checkpoint list](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md) leaves the object-store backend unfinished. A part stores shared pieces of message text once. `text.idx` maps words to pieces; `text.rows` maps pieces to spans. Its search supports AND, OR, NOT, phrases and prefixes. Phrase candidates are checked against the stored text; the index does not keep word positions. Search covers flushed parts, not the in-memory buffer, values too short to be pieces, or promoted columns. The docs say default flushing may take 30 seconds. These are documented limits, not verified behavior. The checkpoint describes model-based random walks, corruption checks and crash testing; no tests were run here.

| Question | NightsWatchDB public docs | This repo |
|---|---|---|
| Shape | One server, OTLP gRPC and HTTP query API; local disk; object-store backend is a future checkpoint. | One Rust library or server; OTLP HTTP and gRPC. S3 prototype only. |
| Text | `GET /api/v1/search`, indexed shared pieces, phrase checked against text. Buffer not searched. | Indexed text, word and phrase, prefix and contains; see [Node API](../../bindings/node/README.md). |
| Whole trace | Open and list traces. Cross-span Boolean query equivalent to our Q7: not found in docs read. | `findTraces` supports conditions on different spans. |
| Sums | Token totals; docs say long ranges read every part on one thread. | Grouped sums and other aggregates. |
| Updates and security | First arrival wins for duplicate span; scores and annotations supported; trace deletion not built in checkpoint; no auth, TLS or SQL per README. | Upsert, trace deletion, server auth and TLS documented. |
| Scale | Distributed writes and replication not found. | One writer; no distributed cluster. |

Vendor's [checkpoint benchmark](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md) says 8.0 GB of agent trace text, 2 CPUs and 4 GB: word/AND/OR/prefix newest-20 median 0.24–0.30 ms, phrase 1.5 ms, part files including index 87.8 MB. The [benchmark notes](https://github.com/eKuG/NightsWatchDB/blob/main/docs/benchmarks/README.md) describe warm caches and Docker on an Apple M4 Pro. Dataset repetition and exact version matter; do not compare this to our different workload. Vendor also says early experiments used in-process timings against a server and warns against direct comparison. Independent users or complaints: not found in this pass.

### Quail — released and usable today as an AI-SQL engine

**Pitch:** “A fast engine for AI functions in SQL.” [Docs](https://fsdatalab.github.io/quail/docs), [repository](https://github.com/fsdatalab/quail). MIT license; 201 stars on the rendered repository page. Creation and last commit dates are in the metadata table below. PyPI package `quail-engine`; the documented setup needs Python 3.12 and a supported CUDA GPU. Its optional server runs queries on a remote GPU. Paid service and free-tier price: not found.

The [README](https://github.com/fsdatalab/quail) says it extends Apache DataFusion, which parses, plans and executes ordinary SQL. Python registers an Arrow table with `DocumentProvider.from_table`, then `Session.sql(...).collect()` runs a query. AI functions include `AI.IF`, `AI.CLASSIFY`, `AI.SCORE`, and extraction. These invoke models on rows, so output is a model judgment, not exact keyword search. The [engineering post](https://fsdatalab.github.io/blog/introducing-quail/) describes a CPU query executor, GPU inference and reuse of model state; it names trace compaction and labeling as use cases. Its docs show a small SQL example and a result table immediately below the pitch and a “Get started” link. Repo tests are present, but their coverage was not audited and none were run.

| Question | Quail | This repo |
|---|---|---|
| Role | SQL and model inference over registered data. A durable trace store, trace ingest, trace-specific storage format, S3 durability and trace update rules: not established on pages read. | Persistent span and trace store with OTLP and typed JSON queries. |
| Execution | Embedded Python/Rust or optional remote GPU server. | Rust/Node/Python library or server, no model inference in the engine. |
| Queries | SQL and AI decisions on rows; ordinary SQL is provided by DataFusion. Exact trace-oriented text index and cross-span API: not established. | Exact indexed text, cross-span conditions and sums; no SQL or AI function. |
| Data | Arrow input in the example. Data may come from other sources, but a persistent Quail file format was not found. | Local Tantivy files; S3 prototype. |

The [lab's benchmark post](https://fsdatalab.github.io/blog/introducing-quail/) presents its own AI inference workload and GPU methods. It is not a trace-store benchmark and was not independently reproduced. User complaints: not found in this pass. It is more plausible as a layer over trace data than a verified substitute for this store.

## Closed trace-product stores

### SmithDB — closed

**Pitch:** “the data layer for agent observability.” [Launch post](https://www.langchain.com/blog/introducing-smithdb), 2026-05-13. LangChain says Rust, DataFusion and Vortex files; durable object storage, a Postgres metadata store and separate ingestion, query and compaction services. It describes trace trees, text and JSON filtering, threads, and aggregates, and says it serves LangSmith production traffic. [Deployment guide](https://langchain-ai.github.io/terraform/modules/baremetal/SMITHDB.html) describes it as part of LangSmith under an agreement. Standalone engine license, standalone price and independent release: not found. LangSmith self-hosting is not evidence of a freely usable standalone database. The launch presents an architecture graphic and a latency table before a “Try SmithDB” call to action.

LangChain's own production figures: median trace tree load 92 ms, text search 400 ms, run filtering 82 ms. The launch does not specify a comparable fixed dataset and machine in the table. The same page says up to 15× in its key takeaways and up to 12× in the body; do not silently reconcile them. These numbers are not an independent comparison. SmithDB offers distributed services, unlike this repo's single writer, but has more moving parts. Exact licensing, free tier and independently confirmed customer complaints: not found.

### Brainstore — closed

**Pitch:** “the purpose-built database for the AI engineering era.” [Launch](https://www.braintrust.dev/blog/brainstore), 2025-03-03; [architecture](https://www.braintrust.dev/blog/brainstore-architecture), 2026-04-06. Braintrust describes object storage, Tantivy-backed indexing, trace-local segments, a write-ahead log, metadata, Redis coordination, SQL/BTQL and separate read/write scaling. Its launch describes a Rust binary plus object storage, Postgres and Redis, so “one binary” does not mean no dependencies. The [Nitro post](https://www.braintrust.dev/blog/nitro) says its newer asynchronous execution is enabled for SaaS and bring-your-own-cloud customers. Standalone engine release/license/price: not found; do not confuse self-hosting the product with a standalone open database. The launch page uses the claim “80x faster” and a benchmark table; that is marketing, not our result.

Braintrust's own March 2025 comparison used 3,925,153 documents of 25 KB, and measured 240 ms for a text query against unnamed alternatives; its hardware and exact engine configurations were not established from the material read. Its [2026 Nitro study](https://www.braintrust.dev/blog/nitro) used three days of production data, 300 GB index, 32 vCPUs, 128 GiB RAM, NVMe and 15 Gbps network; it compared Nitro off/on on selected slow shapes and also A/B-tested live traffic. Different workload and system from ours. Independent user complaints: not found in this pass.

### Pydantic Logfire / fusionfire — closed

Pydantic's [job description](https://pydantic.dev/jobs/principal-datafusion-engineer) names `fusionfire`, a Rust store built on DataFusion and Arrow, with Parquet on object storage, compaction, distributed execution and Redis coordination. It says billions of telemetry records and sub-second query latency; that is a vendor claim without a comparable benchmark setup. [SQL docs](https://pydantic.dev/docs/logfire/reference/sql/) explain span and metric tables and a parent/child self-join. [Enterprise documentation](https://pydantic.dev/docs/logfire/deploy/enterprise/) describes cloud, dedicated and self-hosted Logfire. Standalone store access, license, price, full-text capability, benchmarks and independent complaints: not found. SQL and multi-node execution are public differences; no performance conclusion is justified. Landing page of the store itself: not found.

## Other thread leads

Unless stated otherwise, specific prices, independent customer complaints and a reproducible agent-trace benchmark were not found in the pages read. “Closed” below means that the standalone store and its license were not found, not that all of the surrounding product's code is closed.

### HydraDB — early

**Pitch:** “HydraDB - fast graph database on object storage.” [Repository](https://github.com/hydra-db/hydradb); [home](https://hydradb.com/). Rust, AGPL-3.0. It describes a distributed graph database on SlateDB, S3-compatible durable storage, separately scaled query and index nodes, and OpenCypher graph queries. It advertises knowledge graphs and agent context rather than a documented trace-specific storage API. Exact trace text search, cross-span query and sums not established. The page has a “Start building” call to action, customer logos and a graph/context pitch. Its repository advertises benchmarks, but their complete conditions were not read. Self-hosting appears in repo deployment documentation; managed-service price and independent complaints not checked. No result from our comparison applies.

### Laplace — early

**Pitch:** “Schemaless columnar database built on object storage, Apache Vortex, and elastic compute.” [Repository](https://github.com/alex-holovach/laplace); [home](https://laplacedb.org/) could not be read. The repository describes Cloudflare Workers, native leaf services, Vortex blocks in R2 and a SQL endpoint with `GROUP BY`. It is a general event analytics engine, not established as a trace-specific product. Its license was not found on the rendered repository page; source visible does not establish an open-source license. Release, exact text-search and trace semantics, price and production maturity not established. Landing page layout and complaints not found.

### TracePress — released and usable today as an analysis layer

The [Apache-2.0 repository](https://github.com/Ziems/tracepress) describes Python map/reduce with language models over agent trajectories, built on DSPy, and gives a package install. It showed 45 stars. It gives natural-language examples of finding failure patterns. A durable OTLP database, exact indexed text search, S3 storage, cross-span filters and numeric sums are not established. This is an analysis layer that may consume stored data, rather than a verified replacement store. The README starts with example questions and install code. License or price of model providers is separate. Independent complaints and benchmark not found.

### TrajectoryStore / Judgment Labs — closed

Judgment's [home page](https://www.judgmentlabs.ai/) says “Find and fix what your agents get wrong” and says its monitoring product is publicly available. It offers a free-entry call to action and shows a concrete retry-loop example. That page did not establish the existence, architecture, license, availability or standalone use of a product named TrajectoryStore; the CSV's name remains a thread claim. Text search is marketed for the product, but exact database semantics, sums, S3 and benchmarks were not found. Independent complaints and full price terms not checked.

### DenaliDB / Oodle — closed

Oodle's [traces page](https://www.oodle.ai/product/agent-observability/traces) says “Every session, in full,” advertises full prompt, reply and tool-call search, and presents a “Start Free” link. It claims a conversation can be found in under a second, without a reproducible workload on that page. The page presents a trace example and monitoring fields. Its exact storage design, standalone license, usable engine release, SQL and full pricing were not established there. Do not equate the trace product's availability with a separately available database. Independent complaints not found.

### WildEdge — closed

[Home](https://wildedge.dev/) says “Know where your AI struggles in the real world.” It shows examples of a cloud fallback and failed tool lookup and offers a demo and sign-in. It describes traces and SQL drilldown. A separately released database, engine architecture, license, object-store use, complete query features and benchmark were not established. Independent complaints and exact pricing not checked.

### Mixpeek MVS — closed

[MVS](https://mixpeek.com/mvs) advertises vector storage on object storage, dense, sparse and BM25 text search, and managed indexing. This is a vector/search service, not an established agent-trace database. Trace graph queries, sums, self-hosting, engine license and reproducible benchmark were not established. Its page offers a “Start” link and describes two paths, bringing vectors or managed file indexing. Price and user complaints not checked.

### Future AGI — released and usable today as a platform

The [repository](https://github.com/future-agi/future-agi) calls the platform self-hostable and Apache-2.0. It documents an application container alongside Postgres and ClickHouse for standalone deployment, and Redis and Temporal in its architecture. It identifies ClickHouse as span and time-series storage. The platform is broader than the database, and a standalone trace-store package or license for a separate storage layer was not found. The README leads with features, install and architecture; exact trace query behavior, price and a reproducible storage benchmark were not checked. Independent complaints not found.

### Jazz — released and usable today as a general data layer

[Jazz](https://jazz.tools/) calls itself “the data layer that you own,” with tables, blobs, durable streams, live queries and declarative permissions. It says it runs in an existing cloud backend. Its page presents cloud-to-client data flow and code. Its use specifically as an agent trace database is only a CSV thread claim here; trace-native search, sums, storage layout, license and performance on traces were not established. Price and complaints not checked.

## Additional nearby projects found

### IMBH — released and usable today

[Repository](https://github.com/moriyoshi/imbh): “A small-footprint, embeddable observability database for Rust.” Apache-2.0; 6 stars on the page read. The author says v0.1.0 crates are published and describes local Parquet segments with a Tantivy index, DataFusion SQL, typed Rust APIs, OTLP, and an optional server. Logs and metrics are in scope as well as traces. It says no distribution or replication, no point deletes/updates, and one writer. SQL and multiple signal types are differences; this repo documents upserts and trace deletion. Independent test, S3 storage, user complaints, creation and last commit dates are in the metadata table below. The README leads with library-first positioning and explicit constraints. Author's footprint figures are not our measurements.

### Pitot — early

The [repository](https://github.com/labstack/pitot) describes an Apache-2.0 single binary for agent-operated observability, OTLP ingest, local Parquet, SQL analytics, browser and MCP. It explicitly says pre-release and no migration paths. It covers logs, metrics and traces, and is a broader product rather than a dedicated embedded trace store. Exact agent trace text-search semantics, S3 support, benchmark, independent complaints and repository dates are in the metadata table below. Its landing README uses a concrete setup command and product screenshot.

## Ideas, not named products

These five descriptions come from the [CSV](5-databases-thread.csv); I could not read the original replies. None is a performance comparison or proof a product exists.

- **Event-sourced databases — an idea.** Treat a run as a sequence of events. This repo already has spans and a write log, but no claim is made that it implements an event-sourced database.
- **Index plus S3 — an idea.** Put searchable index files over object storage. This repo's S3 integration is a prototype; the real-service and cold-query questions are open ([S3 status](../S3.md)).
- **Rust rewrite of a column database — an idea.** A proposed new architecture, not an identified implementation. This repo is Rust on a search library and has a different query API.
- **Unnamed database — an idea.** No name or public product evidence in the list; cannot compare it.
- **ZenML open version — an idea.** The CSV records a suggestion, not a release. [ZenML](https://www.zenml.io/) exists as a product, but the page does not establish that this proposed database exists.

## What to run ourselves next

1. NightsWatchDB on the same synthetic and real text, with correct-answer checks, fresh writes, disk bytes and crash recovery. Its deduplication could materially change the storage result on repeated prompts. Compare both engines over the same interface and include buffer freshness.
2. IMBH on the same checks, particularly phrase search, cross-span queries, grouped sums, disk bytes and update/delete requirements. It is a released embedded Tantivy competitor with SQL.
3. Quail as a separate downstream AI-judgment workload, only if suitable GPU hardware is available. Check model accuracy and cost as well as throughput. It does not replace exact storage comparisons.
4. SmithDB, Brainstore and fusionfire only if independently accessible under their product terms. Use the same data, answer checks and complete cost and topology; otherwise mark not tested.

## Landing page ideas

- Show one real trace question and the exact API call, as [Quail](https://fsdatalab.github.io/quail/docs) does with SQL and its result table. Use an actual tested example from this repo.
- Explain the process and dependencies in one view, taking the concise first paragraph of [NightsWatchDB](https://github.com/eKuG/NightsWatchDB) as a model. Mark S3 as prototype.
- Use a concrete failure story, like [WildEdge](https://wildedge.dev/)'s failed lookup, to make cross-span questions understandable.
- Put a clear measurement table next to the workload and limitations, inspired by [SmithDB](https://www.langchain.com/blog/introducing-smithdb) and [Brainstore](https://www.braintrust.dev/blog/brainstore); only show this repo's checked runs, with dates and links.
- Name constraints alongside benefits, as [IMBH](https://github.com/moriyoshi/imbh) does for one writer and missing point updates.

## Open research

The complaint study now has a small counted sample, but it is not a comprehensive survey and Jazz and Hacker News remain open. Pricing, licenses and release status where marked not found need primary-source follow-up. Screenshots and visuals were not inspected. Search did not prove that no other competitors exist. Several short leads need deeper official docs and benchmark methodology before launch decisions. Do not copy these unknowns into a comparison as absent features.

## Public repository metadata

Read 2026-11-30 from each linked GitHub repository API and the latest default-branch commit API. Creation is the repository creation date, not first release. Commit date is the committer date, not a release or proof of maintenance. Counts change. HydraDB's API license field says `NOASSERTION`; its [README](https://github.com/hydra-db/hydradb) states AGPL-3.0. Laplace has no recognized license in the API.

| repository (metadata source) | created UTC | latest default-branch commit UTC | stars |
|---|---|---|---:|
| [NightsWatchDB](https://api.github.com/repos/eKuG/NightsWatchDB) | 2026-11-25 | [2026-11-30](https://github.com/eKuG/NightsWatchDB/commit/f8e7aa45702db1f40d0b5ae346e4ee77c8d8d6b6) | 0 |
| [Quail](https://api.github.com/repos/fsdatalab/quail) | 2026-08-01 | [2026-11-30](https://github.com/fsdatalab/quail/commit/e2cbb26e747c8a46ce718b0d72fb353a420ef56f) | 202 |
| [HydraDB](https://api.github.com/repos/hydra-db/hydradb) | 2026-07-03 | [2026-11-24](https://github.com/hydra-db/hydradb/commit/8e1506b9449128b2f9dcc3abca621c815fbae37c) | 13,110 |
| [Laplace](https://api.github.com/repos/alex-holovach/laplace) | 2026-11-29 | [2026-11-30](https://github.com/alex-holovach/laplace/commit/a8b56a6b2f59a6338915e4e9c53cebad0a9edc79) | 43 |
| [TracePress](https://api.github.com/repos/Ziems/tracepress) | 2026-09-18 | [2026-11-27](https://github.com/Ziems/tracepress/commit/6f24463460a1b44c05655cc6a69fd3ab621ec49a) | 45 |
| [Future AGI](https://api.github.com/repos/future-agi/future-agi) | 2026-04-23 | [2026-11-27](https://github.com/future-agi/future-agi/commit/7efb6b0e6df13adff277e24ef6b78d3969637d0c) | 2,306 |
| [IMBH](https://api.github.com/repos/moriyoshi/imbh) | 2026-07-19 | [2026-10-18](https://github.com/moriyoshi/imbh/commit/a7c02c4b6c6a90d90b12bfa3dafda669c9c9aec0) | 6 |
| [Pitot](https://api.github.com/repos/labstack/pitot) | 2025-12-15 | [2026-11-25](https://github.com/labstack/pitot/commit/430b8d0dd6827ee455e88f9e046f79c4b52f11b5) | 164 |

## Second pass: source code for the two closest projects

Sources in this section were read **2026-11-30** from public repository source archives. These are code and author statements, not results of running either project. A count of `#[test]` annotations is a static source count, not a count of passing tests: it misses other test forms and includes conditional and ignored tests.

### NightsWatchDB: code details

The [workspace manifest](https://github.com/eKuG/NightsWatchDB/blob/main/Cargo.toml) declares package 0.0.1, Arrow and Parquet 60.2.0, Tokio 1.54.1, Axum 0.8.9 and OTLP protobuf 0.33.1. Its own [text tokenizer](https://github.com/eKuG/NightsWatchDB/blob/main/crates/textindex/src/tokenizer.rs) works on bytes: ASCII letters and numbers and all non-ASCII bytes are token bytes; only ASCII case is folded. Thus uninterrupted Chinese or Thai text stays in one run, not words segmented by language; punctuation encoded as non-ASCII bytes also stays in the run. Its [format design](https://github.com/eKuG/NightsWatchDB/blob/main/docs/DESIGN.md) has a write log, manifest, Parquet span and summary parts, trace index, shared text pieces and text index. The [checkpoint](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md) says phrase candidates are checked against message text, without word positions.

The actual [HTTP routes](https://github.com/eKuG/NightsWatchDB/blob/main/crates/server/src/api.rs) include `GET /healthz`, `/api/v1/stats`, `/api/v1/traces`, `/api/v1/traces/{trace_id}`, `/api/v1/tokens`, `/api/v1/search`, and `POST /api/v1/annotations`. The [server documentation](https://github.com/eKuG/NightsWatchDB/blob/main/crates/server/README.md) says the trace route returns its spans; token sums are grouped by operation. A general two-different-spans predicate and percentile endpoint were not found in those routes. OTLP gRPC receives spans. The server has neither authentication nor TLS. `--retention 7d` is documented; trace deletion is not built. Multi-tenant isolation was not found.

The [write log](https://github.com/eKuG/NightsWatchDB/blob/main/crates/wal/README.md) says normal acknowledgments follow a disk sync, and recovery replays acknowledged records; a disconnected or unacknowledged request may still reappear. A no-sync mode is for tests and benchmarks and does not give that guarantee. Corruption or a failed sync is a different case; the log docs describe errors and manual recovery. The [test tree](https://github.com/eKuG/NightsWatchDB/tree/main/crates/engine/tests) includes `model.rs`, `crash_stages.rs` and `crash_annotations.rs`. A static source search found 858 literal Rust `#[test]` or `#[tokio::test]` annotations under `crates`; no test was executed. The [benchmark directory](https://github.com/eKuG/NightsWatchDB/tree/main/bench) includes trace generation, corpus preparation and a query harness; the [bench report](https://github.com/eKuG/NightsWatchDB/blob/main/docs/benchmarks/README.md) describes warm-cache server workloads.

| Question | NightsWatchDB | Magpie |
|---|---|---|
| Shape and files | One server, local Parquet parts and its own text index; object-store backend is a future checkpoint. [Design](https://github.com/eKuG/NightsWatchDB/blob/main/docs/DESIGN.md), [checkpoints](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md). | Embedded Rust, Node or Python, or server; Tantivy files; S3 prototype. [Product](../PRODUCT.md), [S3](../S3.md). |
| Write safety | Synced write log before normal acknowledgement; replay after crash. [WAL](https://github.com/eKuG/NightsWatchDB/blob/main/crates/wal/README.md). | Configurable write-log durability and replay. [Node README](../../bindings/node/README.md). |
| Search | Piece-level index, no positions, phrase verification; ASCII-only case folding, byte runs for non-ASCII. [Tokenizer](https://github.com/eKuG/NightsWatchDB/blob/main/crates/textindex/src/tokenizer.rs), [checkpoint](https://github.com/eKuG/NightsWatchDB/blob/main/docs/CHECKPOINTS.md). | Indexed words and phrases, prefix and contains. [Node README](../../bindings/node/README.md); multilingual tokenizer rules in [FINDINGS](../FINDINGS.md). |
| Whole trace | Trace-by-ID and lists; two-span predicate not found in routes. [API](https://github.com/eKuG/NightsWatchDB/blob/main/crates/server/src/api.rs). | Trace fetch and `findTraces` across different spans. [Node README](../../bindings/node/README.md). |
| Aggregates | Token totals; general percentiles not found in routes. [Server README](https://github.com/eKuG/NightsWatchDB/blob/main/crates/server/README.md). | Grouped sums and percentiles. [Node README](../../bindings/node/README.md). |
| Operations | Time retention, no trace delete, no auth or TLS; multi-tenant isolation not found. [Server README](https://github.com/eKuG/NightsWatchDB/blob/main/crates/server/README.md). | Trace delete, retention, API-key tenant routing and TLS. [Server README](../../crates/server/README.md). |

**Ahead:** shared message-piece storage may reduce repeated prompt storage; its published result is not a comparison on our data. **Magpie ahead:** documented cross-span filters, deletion, server authentication and TLS. **Cannot tell without running:** relative speed, disk cost, crash behavior and operational reliability.

### IMBH: code details

The [workspace manifest](https://github.com/moriyoshi/imbh/blob/main/Cargo.toml) declares workspace 0.9.0, DataFusion 54, Arrow and Parquet 58.3.0, Tantivy 0.26 and OpenTelemetry 0.32. These are current source declarations, not necessarily the version in an installed release. [Storage](https://github.com/moriyoshi/imbh/tree/main/crates/imbh-storage) uses a write log, manifest and local Parquet segments; [index code](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-index/src/lib.rs) creates per-segment Tantivy indexes with term frequencies but no positions. Its [tokenizer](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-core/src/text.rs) lowercases and splits at non-alphanumeric characters. `matches_terms` requires all query tokens, not a phrase in order; its comment calls phrase syntax future work. Continuous letters in scripts without spaces form a run. Exact behavior for particular Unicode strings was not run or printed.

[Configuration](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-core/src/config.rs) defines `WalMode::Always` (sync per ingest), `Interval` (default one second, but manual maintenance may only sync on flush or close), and `Off` (OS durability). Async ingest can acknowledge a queue before append; a receipt is not always durable. The [embedding guide](https://github.com/moriyoshi/imbh/blob/main/docs/EMBEDDING.md) explains `durable_through`, `flush` and receipts. Data not synced can be lost on machine failure; WAL recovery does not make an unsynced receipt a durability promise.

The [public API](https://github.com/moriyoshi/imbh/blob/main/crates/imbh/src/lib.rs) exposes `Db::builder`, `ingest_otlp_traces`, `traces`, `sql`, `flush`, `maintain` and `close`. [Trace calls](https://github.com/moriyoshi/imbh/blob/main/crates/imbh/src/traces.rs) include `traces().get`, `get_many`, `search`, and `span_metrics`. `get` queries raw trace ID and orders spans by start. `span_metrics` computes approximate p50, p95 and p99 duration; arbitrary SQL is available. Its typed `search` builds one span subquery and joins its span predicates with AND: those predicates apply to one span. SQL is also exposed, so a caller may express other joins; exact two-step SQL correctness and speed were not tested. The [README](https://github.com/moriyoshi/imbh) says retention only, no point update/delete and no distribution/replication. Production multi-tenant isolation and server TLS/auth were not established.

The [storage code](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-storage/src/lib.rs) includes crash-injection support and recovery tests. A static source search found 762 literal Rust `#[test]` and `#[tokio::test]` annotations under `crates`; this does not prove their results or include all test forms. A model test specifically equivalent to this repo's state model was not established. The [benchmark sources](https://github.com/moriyoshi/imbh/tree/main/examples/bench) include general, span-index, attribute, pruning and UI workloads; measurements were not reproduced. Released-version details are in the release notes below.

| Question | IMBH | Magpie |
|---|---|---|
| Shape | Embeddable Rust; optional reference server; local Parquet and Tantivy. [README](https://github.com/moriyoshi/imbh). | Rust, Node and Python, or OTLP server; Tantivy files. [Product](../PRODUCT.md). |
| Durability | Configurable WAL sync and asynchronous receipts. [Config](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-core/src/config.rs). | Configurable WAL durability. [Node README](../../bindings/node/README.md). |
| Text | Token AND, no positions; phrase syntax future. [Tokenizer](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-core/src/text.rs), [index](https://github.com/moriyoshi/imbh/blob/main/crates/imbh-index/src/lib.rs). | Phrase, word, prefix and contains. [Node README](../../bindings/node/README.md). |
| Whole trace | `get`, `get_many`, `search`; typed search joins its span predicates on one span. Two-step SQL was not tested. [Trace API](https://github.com/moriyoshi/imbh/blob/main/crates/imbh/src/traces.rs). | `getTrace`, `findTraces` with separate span conditions. [Node README](../../bindings/node/README.md). |
| Aggregates | SQL, span metrics and approximate duration percentiles. [Trace API](https://github.com/moriyoshi/imbh/blob/main/crates/imbh/src/traces.rs). | Grouped sums and percentiles; no SQL. [Node README](../../bindings/node/README.md). |
| Operations | Retention only; no point updates/deletes or cluster. [README](https://github.com/moriyoshi/imbh). | Upserts and trace deletion; one writer per store. [Node README](../../bindings/node/README.md). |

**Ahead:** SQL and one embedded library for logs, metrics and traces. **Magpie ahead:** documented phrase search, span upsert and trace deletion. **Cannot tell without running:** speed, space, full two-step query equivalence and comparative crash behavior.

## Second pass: release, product and design notes

All links in this section were opened on **2026-11-30**. GitHub API contributor counts are the first page, not a verified lifetime count; a contributor can be a bot or maintainer. [NightsWatchDB](https://api.github.com/repos/eKuG/NightsWatchDB/contributors?per_page=100) returned one contributor and [no releases](https://api.github.com/repos/eKuG/NightsWatchDB/releases?per_page=5). [IMBH](https://api.github.com/repos/moriyoshi/imbh/contributors?per_page=100) returned two contributors. Its [releases](https://api.github.com/repos/moriyoshi/imbh/releases?per_page=5) included v0.9.0 on 2026-09-13 and distribution v0.9.0 on 2026-09-15. First commit dates remain open: repository creation dates above are not first commit dates, and the follow-up API request was rate-limited.

**Pitot.** The [repository](https://github.com/labstack/pitot) says pre-release, with one Go binary, OTLP HTTP/gRPC, Parquet, DuckDB, a query language, an agent and a UI. It lists local durable batches and trace indexes; object-storage production path, exact phrase and two-step semantics, log sync guarantees, retention behavior, percentiles, auth and TLS require source review. Its [releases](https://api.github.com/repos/labstack/pitot/releases?per_page=5) include alpha `v2026.11.14-alpha`, published 2026-11-23. It is Apache-2.0. The repository has tests and benchmark material; their counts and crash/model coverage were not checked. This is an incomplete code review, not a negative capability finding.

**Quail.** The [README and example](https://github.com/fsdatalab/quail) register input tables and run AI functions in DataFusion SQL; a trace can be *input data*, but I found no evidence that Quail persists or ingests trace records as its own trace store. The optional server saves query runs; that is not evidence of a durable OTLP trace database. Text index, WAL, trace fetch/update, trace retention, authentication and tenancy are not established. SQL aggregation follows its DataFusion interface, but exact supported percentile calls were not checked. Its [releases](https://api.github.com/repos/fsdatalab/quail/releases?per_page=5) include v0.2.0 on 2026-11-20. The repo has tests and benchmark folders; test counts and crash coverage were not audited.

**SmithDB's text index and fresh reads.** LangChain's [index design](https://www.langchain.com/blog/full-text-search-in-smithdb-designing-an-inverted-index-for-object-storage) and [construction post](https://www.langchain.com/blog/full-text-search-in-smithdb-constructing-and-querying-our-inverted-index-pt-2), dated 2026-06-10 and 2026-06-25, describe its own inverted index on object storage. The latter says indexing is inline, fresh runs are searchable within seconds, and queries for the leading edge can read from the ingest node's local storage. It says string interning reduced construction time about 2.2× in its own benchmark; workload and machine for that figure were not established. The [launch](https://www.langchain.com/blog/introducing-smithdb) names large and nested payloads, long-lived spans and complex query patterns as motivations. A concise vendor quote is “every unnecessary request adds latency” for object-store search. The [self-hosting guide](https://langchain-ai.github.io/terraform/modules/baremetal/SMITHDB.html) describes SmithDB as part of LangSmith, with S3-compatible storage and a metadata database; standalone terms remain unknown. Its launch claims both up to 12× and 15× in different places; neither is our test. Specific cost figures and a complete census of its talks were not established.

**Brainstore's write path and vendor benchmarks.** Its [architecture post](https://www.braintrust.dev/blog/brainstore-architecture) says writes append to an object-storage WAL, then background processing and compaction produce trace-local indexed segments; Redis assigns transaction IDs. It uses Tantivy and additional indexed formats. The launch described all data on object storage as simpler to operate and said traditional warehouses struggle with deeply nested, changing JSON. The [Nitro post](https://www.braintrust.dev/blog/nitro) reports a vendor-run test on 4 million spans and 40 GB deduplicated, shuffled FineWeb text on one 16-vCPU, 64-GiB machine with S3 and local NVMe. It used 10 warm and 3 cold runs; S3 caches could not be cleared. One no-match phrase was 698 ms cold for Nitro plus shingles; one vendor returned an incorrect native phrase result, so its timing was excluded for that query. Different schemas were used for aggregate fields. These are the vendor's terms and figures, not a Magpie comparison. [Braintrust pricing](https://www.braintrust.dev/pricing) is for the platform; standalone database price or license was not found. Its architecture post says object storage was chosen for durability and low cost, not a measured total cost for this workload.

**Logfire.** Pydantic's [SQL documentation](https://pydantic.dev/docs/logfire/reference/sql/) and [engineering role](https://pydantic.dev/jobs/principal-datafusion-engineer) say DataFusion/Arrow, Parquet object storage, caching and distributed execution. The role calls out query planning, custom operators, materialized views and compaction. Exact text index, serving fresh writes and a published reproducible trace-store cost benchmark were not found. [Enterprise deployment](https://pydantic.dev/docs/logfire/deploy/enterprise/) includes self-hosting the product. A separately usable store and its license are not established. A first-party explanation of why this store replaced ClickHouse was not found; do not attribute that decision to Pydantic.

### Other leads: price and access checks

| Lead | Could a team use it as a trace database today? | License, price and release evidence |
|---|---|---|
| HydraDB | Not clear: a graph database is released, but the required trace ingestion and queries have not been established. | [AGPL-3.0 repo](https://github.com/hydra-db/hydradb); [v0.5.0 release](https://api.github.com/repos/hydra-db/hydradb/releases?per_page=5) 2026-11-20. [Pricing](https://hydradb.com/pricing): self-host free, managed $25/month minimum. |
| Laplace | Not clear: SQL event service code exists; agent-trace support and release readiness not established. | [Repo](https://github.com/alex-holovach/laplace) has no recognized license in the API; last commit in metadata table. Price not found. |
| TracePress | No as a standalone durable trace database; yes as a trace analysis library. | [Apache-2.0](https://github.com/Ziems/tracepress), last commit in metadata table; model-provider costs are separate. |
| Judgment / TrajectoryStore | Not clear: a monitoring product is available; separate database not established. | [Product pricing](https://www.judgmentlabs.ai/pricing) shows $0/month beginner tier; standalone engine license and release not found. |
| Oodle / DenaliDB | Not clear: Oodle offers trace observability; separately usable database not established. | [Pricing page](https://www.oodle.ai/pricing); engine license, standalone price and release not found. |
| WildEdge | Not clear: trace product, separate database not established. | [Home](https://wildedge.dev/) links pricing, but [pricing URL](https://wildedge.dev/pricing) was inaccessible to the reader. Engine license and release not found. |
| Mixpeek MVS | Not clear: vector and text search on object storage, trace database semantics not established. | [Pricing](https://mixpeek.com/pricing); standalone engine license and release not found. |
| Future AGI | Yes as a self-hostable platform backed by a database; a separate trace store was not established. | [Apache-2.0 repo](https://github.com/future-agi/future-agi); [v1.59.1](https://api.github.com/repos/future-agi/future-agi/releases?per_page=5) published 2026-11-19. [Pricing](https://futureagi.com/pricing/) lists a 50 GB monthly free tracing/storage tier and 30-day retention. |
| Jazz | Not clear: a general relational data layer exists; trace-specific support was not checked. | [MIT repo](https://github.com/garden-co/jazz); [pricing URL](https://jazz.tools/pricing) was inaccessible. Last release/commit not checked after API rate limiting. |

## Public issues: small sampled themes

Read 2026-11-30. A source is one issue; each issue below is counted once. This is a deliberately small sample, not a prevalence estimate. GitHub's author association identifies owners, members or contributors; those issues are evidence of reported work, not independent customer complaints. I did not reproduce or verify fixes.

- **NightsWatchDB:** no public complaints found in the first [GitHub issue page](https://api.github.com/repos/eKuG/NightsWatchDB/issues?state=all&per_page=100), which returned no issues. This says nothing about private feedback.
- **IMBH, 2 owner reports:** Windows disk open failure, [#3](https://github.com/moriyoshi/imbh/issues/3); duplicate metric timestamps causing failed PromQL reads, [#27](https://github.com/moriyoshi/imbh/issues/27). Both were closed when read; closure alone is not proof of a tested fix.
- **Quail, 3 member reports:** GPU memory exhaustion, [#340](https://github.com/fsdatalab/quail/issues/340); SQL output aliases, [#345](https://github.com/fsdatalab/quail/issues/345); repeated classification work, [#347](https://github.com/fsdatalab/quail/issues/347). The API showed all three open when read.
- **HydraDB, 2 reports:** a reporter with no repository association described edge-write read amplification, [#343](https://github.com/hydra-db/hydradb/issues/343); a contributor reported `EXPLAIN` executing writes, [#348](https://github.com/hydra-db/hydradb/issues/348). Both were open when read.
- **Future AGI, 2 contributor reports:** trace-list rollup latency, [#5066](https://github.com/future-agi/future-agi/issues/5066); self-host setup for workflow search attributes, [#5069](https://github.com/future-agi/future-agi/issues/5069). Both were open when read.
- **Pitot, 2 member reports:** a concurrency test that loses rows, [#499](https://github.com/labstack/pitot/issues/499), closed when read; inconsistent percentile merges, [#483](https://github.com/labstack/pitot/issues/483), open when read. The latter was read through the public API after the web reader timed out.
- **Jazz:** [public repository](https://github.com/garden-co/jazz) found; issue sample not completed because the API rate limit was reached. SmithDB, Brainstore and Logfire Hacker News complaint search did not yield a clearly relevant thread in the results read. This is not proof that no complaints exist.

## Second search: additional direct leads

Searched the web and GitHub-facing results on 2026-11-30 for `embedded agent trace database tantivy otlp rust`, `opentelemetry agent trace store small rust go full text database`, and agent trace database with Tantivy. This is not an exhaustive census.

- **WispTraceDB — early direct competitor.** [MIT repository](https://github.com/GuhaneshT/WispTraceDB) describes an embedded Go package with local directory storage, trace lookup, OTLP conversion, cost and token totals. It lists `Trace`, `Query`, `Costs` and `TokensByModel`. Full-text search and S3 were not established on the README. No comparative run; its benchmark is a vendor reference only.
- **Zenith — alpha direct competitor.** [Apache-2.0 repository](https://github.com/Polarityinc/zenith) describes Rust, OTLP, SQL, a columnar segment format and embedded Tantivy indexes. Its README calls it alpha and says formats may change. Its speed claims are vendor claims, not our comparison. No independent benchmark here.
- **Farfield — early adjacent competitor.** [Apache-2.0 repository](https://github.com/Farfield-Dev/farfield) describes durable agent history in object storage, OTLP ingest and rebuildable search projections. It calls itself pre-release and says auth, tenant isolation and shared distributed indexes are not production-ready. Exact query equivalence not established.
- **Rejected for the database list:** [Tracelift](https://github.com/aryanjp1/tracelift) describes a parser and analysis API for exported files, not a durable ingest database. It may still complement a store.

These three newly found stores have not been run on our data. Add WispTraceDB, Zenith and Farfield to the next-run shortlist after checking installability and exact query support. Their source-level review is in the third-pass sections below; their exact query and recovery behavior still needs verification.

## Proposed comparison rows for this group

All five performance columns—text search, whole-trace questions, sums, load and disk—are **not tested** for every row below. Vendor results linked above are references, not wins or losses. “Not established” is not “does not have.” The repo's own [F1–F4 and F14](../FINDINGS.md) give the limits of the separate comparisons: one laptop, synthetic text, network trips for servers, and configurations that were not comprehensively tuned. [F21](../FINDINGS.md) describes run-to-run variation; [S3](../S3.md) is a prototype. Magpie's current documented product has one writer and no distributed cluster or SQL ([product](../PRODUCT.md)).

| Store | Runs inside app / files on S3 / many servers and replicas / SQL | Status and result |
|---|---|---|
| NightsWatchDB | Server / planned / not established / no | Early; not tested. [Code and docs](https://github.com/eKuG/NightsWatchDB). |
| IMBH | Rust library / not established / no / yes | Released library; not tested. [Repo](https://github.com/moriyoshi/imbh). |
| WispTraceDB | Go library / not established / no multi-machine writer per README / no full SQL | Early; not tested. [Repo](https://github.com/GuhaneshT/WispTraceDB). |
| Zenith | Server / local or object storage described / cluster details not checked / yes | Alpha; not tested. [Repo](https://github.com/Polarityinc/zenith). |
| Farfield | Not established / yes / shared distributed indexes not production-ready / not established | Pre-release; not tested. [Repo](https://github.com/Farfield-Dev/farfield). |
| Quail | Python/Rust engine or remote GPU server / trace-store persistence not established / not established / yes | Released query and inference layer; storage comparison not tested. [Repo](https://github.com/fsdatalab/quail). |
| SmithDB | Standalone use not established / yes / distributed services / standalone SQL not established | Closed product component; not tested. [Launch](https://www.langchain.com/blog/introducing-smithdb). |
| Brainstore | Standalone use not established / yes / distributed services / yes | Closed product component; not tested. [Architecture](https://www.braintrust.dev/blog/brainstore-architecture). |
| fusionfire | Standalone use not established / yes / distributed execution / yes | Closed product component; not tested. [Pydantic](https://pydantic.dev/jobs/principal-datafusion-engineer). |
| HydraDB | Not established / yes / distributed graph nodes / OpenCypher, not SQL | Released graph engine; trace fit not established; not tested. [Repo](https://github.com/hydra-db/hydradb). |
| Laplace | Not established / R2 / multiple services / yes | Early general event engine; not tested. [Repo](https://github.com/alex-holovach/laplace). |
| TracePress | Python layer / store not established / not established / not established | Analysis layer; not tested. [Repo](https://github.com/Ziems/tracepress). |
| Judgment / TrajectoryStore | Not established / not established / not established / not established | Product public; separate store not established; not tested. [Home](https://www.judgmentlabs.ai/). |
| Oodle / DenaliDB | Not established / not established / not established / not established | Product public; separate store not established; not tested. [Home](https://www.oodle.ai/product/agent-observability/traces). |
| WildEdge | Not established / not established / not established / SQL drilldown advertised | Product public; standalone store not established; not tested. [Home](https://wildedge.dev/). |
| Mixpeek MVS | Not established / yes / not established / not established | Managed vector/search service; not tested. [MVS](https://mixpeek.com/mvs). |
| Future AGI | Multi-service platform / not established / distributed deployment documented / underlying database SQL | Released platform; not tested. [Repo](https://github.com/future-agi/future-agi). |
| Jazz | Backend data layer / not established / not established / relational queries | General data layer; trace fit not established; not tested. [Repo](https://github.com/garden-co/jazz). |
| Pitot | One server / local / not established / yes | Pre-release; not tested. [Repo](https://github.com/labstack/pitot). |
| Event-sourced database, index plus S3, Rust rewrite, unnamed database, ZenML proposal | Design ideas in the [thread CSV](5-databases-thread.csv), not identified comparable products. | Not tested. |

## Third pass: three more public code reviews

Public source archives and linked pages read **2026-11-30**. Code paths describe what is present, not proof that it passes in production. No code, test or benchmark was run. GitHub API requests returned a rate-limit error; web repository, releases and public commit Atom feeds were read instead. Repository creation dates and contributor totals for these three were not established; do not treat the first release as the creation date.

### Zenith — alpha

[Polarity's repository](https://github.com/Polarityinc/zenith) is Apache-2.0; its page showed 141 stars. [Release v0.0.1](https://github.com/Polarityinc/zenith/releases) is listed on May 13 (the rendered page did not show the year); the [default-branch feed](https://github.com/Polarityinc/zenith/commits/main.atom) reports latest commit 2026-06-03 UTC. Contributors and repository creation date: not established.

The [workspace](https://github.com/Polarityinc/zenith/blob/main/Cargo.toml) declares Rust, Tantivy 0.22, Arrow/Parquet 53, object_store 0.11 and sqlx 0.8. Its [architecture](https://github.com/Polarityinc/zenith/blob/main/docs/ARCHITECTURE.md) describes PAX columnar `.zseg` segments sorted by trace and containing a Tantivy index; the catalog is Postgres for the multi-service deployment. The local quickstart uses local files and an in-memory catalog. An object-store WAL is published with conditional PUT; the design says it is queryable after object-store acknowledgement. Durability before that acknowledgement and behavior of the local/in-memory catalog across crashes need a run; [runbook](https://github.com/Polarityinc/zenith/blob/main/docs/RUNBOOK.md) and architecture describe different sync details, so do not promise a particular recovery point.

[FTS builder](https://github.com/Polarityinc/zenith/blob/main/crates/zen_fts/src/build.rs) uses Tantivy `TEXT`; [query code](https://github.com/Polarityinc/zenith/blob/main/crates/zen_fts/src/query.rs) parses phrases and includes a `phrase_query_works` test. The exact underlying position setting was not independently verified. [HTTP routing](https://github.com/Polarityinc/zenith/blob/main/crates/zen_server/src/http.rs) exposes `POST /v1/ingest`, `/v1/traces` for OTLP, `/v1/query`, `/v1/compact` and `/v1/compact-full`, and `GET /v1/segments`. A trace can be selected by `trace_id` using query filtering ([executor](https://github.com/Polarityinc/zenith/blob/main/crates/zen_query/src/executor.rs)). The SQL parser and executor contain sum and percentile implementations ([parser](https://github.com/Polarityinc/zenith/blob/main/crates/zen_ql/src/sql.rs), [executor](https://github.com/Polarityinc/zenith/blob/main/crates/zen_query/src/executor.rs)). A tested query for conditions on two distinct spans was not found. Individual trace delete and a keep-N-days interface were not found; architecture mentions tombstones, which alone do not prove a public delete API.

[Server source](https://github.com/Polarityinc/zenith/blob/main/crates/zen_server/src/http.rs) includes optional HTTP TLS; [auth docs](https://github.com/Polarityinc/zenith/blob/main/docs/RUNBOOK.md) describe tenant JWT claims. Integration files include multi-tenant and TLS cases. The [chaos test](https://github.com/Polarityinc/zenith/blob/main/tests/chaos/kill_writer.rs) *simulates* crash lifetimes using an in-memory object store; it does not itself kill a process. [Bench code](https://github.com/Polarityinc/zenith/tree/main/crates/zen_bench) defines loads and query workloads; author numbers were not reproduced. README calls it alpha and warns the disk and wire formats may change.

| | Zenith has | Magpie has |
|---|---|---|
| Runtime | Rust server, SQL, local or object-store layout ([README](https://github.com/Polarityinc/zenith)). | Embedded libraries or server, no SQL; S3 prototype ([product](../PRODUCT.md), [S3](../S3.md)). |
| Search | Tantivy phrase-query code ([FTS](https://github.com/Polarityinc/zenith/blob/main/crates/zen_fts/src/query.rs)). | Word and phrase search ([Node](../../bindings/node/README.md)). |
| Trace / sums | Trace-ID filter, sum and percentile code; two-span query not established ([executor](https://github.com/Polarityinc/zenith/blob/main/crates/zen_query/src/executor.rs)). | Trace fetch, cross-span filters, aggregates ([Node](../../bindings/node/README.md)). |
| Access | Tenant claims and optional HTTP TLS ([runbook](https://github.com/Polarityinc/zenith/blob/main/docs/RUNBOOK.md), [HTTP](https://github.com/Polarityinc/zenith/blob/main/crates/zen_server/src/http.rs)). | Tenant keys and TLS ([server](../../crates/server/README.md)). |
| Retention / delete | Public trace-delete and retention call not found ([routes](https://github.com/Polarityinc/zenith/blob/main/crates/zen_server/src/http.rs)). | Trace deletion and retention ([server](../../crates/server/README.md)). |

**Ahead:** SQL and an object-storage design are present. **Magpie ahead:** documented cross-span filters and trace deletion. **Cannot tell without running:** correctness, performance, disk size, practical multi-node behavior and crash recovery.

### WispTraceDB — early

[GuhaneshT's repository](https://github.com/GuhaneshT/WispTraceDB) is MIT; the page showed one star. The [releases page](https://github.com/GuhaneshT/WispTraceDB/releases) showed none. The [default-branch feed](https://github.com/GuhaneshT/WispTraceDB/commits/main.atom) reports latest commit 2026-10-30 UTC. Creation date and contributor total: not established.

[go.mod](https://github.com/GuhaneshT/WispTraceDB/blob/main/go.mod) names Go 1.23 and Pebble 1.1.5. [Segment code](https://github.com/GuhaneshT/WispTraceDB/blob/main/internal/segment/writer.go) writes local immutable `.seg` files; [DB code](https://github.com/GuhaneshT/WispTraceDB/blob/main/db.go) uses a local WAL. Its ingest code says a span's WAL append is fsynced before success; indexed visibility can lag, and `Sync` waits for it. [Crash tests](https://github.com/GuhaneshT/WispTraceDB/blob/main/tests/fault_injection_test.go) actually force-kill a worker and compare acknowledged spans after recovery; these were not run here.

The [query API](https://github.com/GuhaneshT/WispTraceDB/blob/main/query.go) includes `Query`, `Traces`, `Costs`, `TokensByModel` and `ErrorRate`; [DB API](https://github.com/GuhaneshT/WispTraceDB/blob/main/db.go) includes `Span`, `Trace`, `DeleteSpan` and `DeleteTrace`. `Query` filters spans on exact dimensions. Full-text indexing, positions, phrase search, a two-distinct-span predicate and percentiles were not found in those APIs. No full SQL or network server is claimed. [README](https://github.com/GuhaneshT/WispTraceDB) documents default seven-day retention and `IngestOTLP` for OTLP/JSON, but no OTLP protobuf or gRPC. Multi-tenant authentication and TLS are the embedding application's responsibility, not built-in server features. [Benchmark sources](https://github.com/GuhaneshT/WispTraceDB/blob/main/internal/engine/benchmark_test.go) and [reports](https://github.com/GuhaneshT/WispTraceDB/tree/main/docs/benchmarks) cover engine workloads; we did not reproduce them.

| | WispTraceDB has | Magpie has |
|---|---|---|
| Runtime / durability | Embedded Go, local segment files, synced WAL ([DB code](https://github.com/GuhaneshT/WispTraceDB/blob/main/db.go)). | Rust, Node and Python libraries, or server; configurable WAL ([Node](../../bindings/node/README.md)). |
| Queries | `Trace`, exact-dimension `Query`, cost and token sums; text search and two-span predicates not found ([query](https://github.com/GuhaneshT/WispTraceDB/blob/main/query.go)). | Phrase search, whole-trace conditions and grouped sums ([Node](../../bindings/node/README.md)). |
| Lifecycle | Span and trace delete, retention ([DB code](https://github.com/GuhaneshT/WispTraceDB/blob/main/db.go), [README](https://github.com/GuhaneshT/WispTraceDB)). | Span upsert, trace delete and retention ([Node](../../bindings/node/README.md), [server](../../crates/server/README.md)). |
| Ingest / security | OTLP/JSON conversion; no server ([README](https://github.com/GuhaneshT/WispTraceDB)). | OTLP HTTP/gRPC server, keys and TLS ([server](../../crates/server/README.md)). |

**Ahead:** a native Go embedding API and an explicit sync-before-return contract. **Magpie ahead:** documented text and cross-span queries and an OTLP server. **Cannot tell without running:** speed, disk use and recovery reliability under the same failures.

### Farfield — alpha

[Farfield-Dev's repository](https://github.com/Farfield-Dev/farfield) is Apache-2.0; the page showed zero stars. [v0.1.0-alpha.1](https://github.com/Farfield-Dev/farfield/releases) is a pre-release dated August 20 on the rendered page; year was not shown. The [default-branch feed](https://github.com/Farfield-Dev/farfield/commits/main.atom) reports latest commit 2026-08-21 UTC. Repository creation and total contributor count: not established; the release page lists one contributor to that release, which is not the repository total.

[go.mod](https://github.com/Farfield-Dev/farfield/blob/main/go.mod) declares Go 1.24, AWS SDK v2 S3 and Google Cloud Storage. The [architecture](https://github.com/Farfield-Dev/farfield/blob/main/docs/architecture.md) describes immutable, checksummed JSON history segments and content-addressed blobs in local files, S3-compatible storage or GCS. The segment commit is the visibility boundary; a crash can leave an orphan blob. [README](https://github.com/Farfield-Dev/farfield) says acknowledgements follow durable object commits and indexes are rebuildable, not authoritative. A process-kill crash test was not found in the test files inspected; this is not proof one does not exist.

[Search code](https://github.com/Farfield-Dev/farfield/blob/main/history/search.go) maintains term postings with positions, checks adjacent positions for phrases, and supports quoted phrases, prefix and BM25 ranking in a disposable local search projection. The [server routes](https://github.com/Farfield-Dev/farfield/blob/main/server/server.go) include `POST /v1/traces` (OTLP), `POST /v1/history/segments`, `GET /v1/history/records`, `GET /v1/history/search` and `GET /v1/history/conversations/{conversationID}/timeline`. Filtering records by trace ID is documented; a dedicated trace-by-ID route, two-different-step condition, grouped sums, percentiles, SQL, point delete and keep-N-days enforcement were not found. [Limitations](https://github.com/Farfield-Dev/farfield/blob/main/docs/when-not-to-use.md) say retention enforcement and production tenant isolation/auth are not implemented; HTTPS serving was not established. [Search benchmark](https://github.com/Farfield-Dev/farfield/blob/main/history/search_test.go) includes a 10,000-record search benchmark; no measurements were run here.

| | Farfield has | Magpie has |
|---|---|---|
| Storage | Immutable JSON history and blobs on S3/GCS or local; durable object commit ([architecture](https://github.com/Farfield-Dev/farfield/blob/main/docs/architecture.md)). | Local Tantivy files; real-S3 path still prototype ([S3](../S3.md)). |
| Search | Rebuildable local index with positions, phrase and prefix ([search source](https://github.com/Farfield-Dev/farfield/blob/main/history/search.go)). | Word, phrase, prefix and contains ([Node](../../bindings/node/README.md)). |
| Queries | Record and timeline routes; two-step conditions and aggregates not found ([routes](https://github.com/Farfield-Dev/farfield/blob/main/server/server.go)). | Trace fetch, cross-span predicates, aggregates ([Node](../../bindings/node/README.md)). |
| Access | OTLP HTTP; no production auth or tenant isolation ([limits](https://github.com/Farfield-Dev/farfield/blob/main/docs/when-not-to-use.md)). | OTLP HTTP/gRPC, API keys and TLS ([server](../../crates/server/README.md)). |
| Lifecycle | Retention enforcement is a roadmap item; point delete not found ([limits](https://github.com/Farfield-Dev/farfield/blob/main/docs/when-not-to-use.md)). | Trace delete and retention ([server](../../crates/server/README.md)). |

**Ahead:** an implemented object-storage capture path and content-addressed blobs. **Magpie ahead:** documented cross-span queries, sums, retention and server authentication. **Cannot tell without running:** S3 correctness under failure, search freshness and comparative performance.

### Pitot and Quail: short code follow-up

Read **2026-11-30**. [Pitot's manifest](https://github.com/labstack/pitot/blob/main/go.mod) declares Go, DuckDB and Parquet; its [README](https://github.com/labstack/pitot) documents OTLP, local Parquet, indexed trace reads, SQL, auth and a 30-day default retention. Its [query test](https://github.com/labstack/pitot/blob/main/internal/query/log_window_test.go) uses `p95(duration_ms)`. Exact phrase behavior, deletion, two-step SQL and a process-kill test remain open; they were not established by the code inspected. The documentation calls the product pre-release and warns that migration paths are not provided.

**Quail does not present itself as a trace store:** its [README code](https://github.com/fsdatalab/quail) registers external Arrow tables and executes AI functions over them. This establishes its documented role, but cannot prove that no internal code ever persists any trace-shaped data. Trace ingest, retention and trace-store WAL were not found. The [test tree](https://github.com/fsdatalab/quail/tree/main/tests) and benchmark material exist; no tests were run.
