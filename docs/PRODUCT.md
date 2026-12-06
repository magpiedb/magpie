# Magpie: product plan

This is the top document. It says what the product is, who uses it, what parts it has, and in what order we build them.

- [FINDINGS.md](FINDINGS.md): what we measured (the F sections). Every claim here points to it.
- [PLAN.md](PLAN.md): the engine decisions (the D rows) and the stop conditions. This file uses them. It does not repeat them.

Status: **2026-12-04. M1, M1.5, M2 and M2.5 are built and measured (sections 11 and 15). M3 (the Node and Python packages), M4 (`magpie-server`), M5 (S3 in the core, checked on a localhost MinIO, and once on Amazon S3 from EC2 on 2026-12-05) and the features of M7 are built. Nothing is published yet, and real S3 is not run (ANU-24).** The status item by item: the end of section 15 ("Next, in this order"); what must be true before the launch: [LAUNCH.md](LAUNCH.md). The decisions of section 12 are made.

---

## 1. One sentence

Magpie is a trace store for AI agents. It runs inside your app like SQLite, or as one small server. It keeps its data as files that can live on S3.

## 2. The problem

An agent trace is a tree of spans: one agent run, many model calls and tool calls. Each span holds a big text: prompt in, reply out. A trace store must do three jobs at once:

1. Find text in prompts and replies. Example: "which runs said 'refund'?"
2. Work on whole traces. Example: "traces where a tool failed AND model X ran in a different span".
3. Add up numbers. Example: tokens and cost per model, per user, per day.

What people use today, and what goes wrong (all measured in FINDINGS):

| what people use | what goes wrong |
|---|---|
| ClickHouse (Langfuse, Opik, Helicone, Laminar, Weave) | Text search is 5 to 170 ms with an index and up to 22 s without one. Phrase search stays slow. You must run a server. (F2, F4) |
| SQLite + FTS5 | Text search is fast. Sums and cross-span queries are 25x to 90x slower. The file changes in place, so it cannot live on S3. (F5) |
| Quickwit (by the Tantivy team, now part of Datadog) | A search cluster for logs. No joins, so trace queries need several calls and a merge in your code. (F6) |
| ParadeDB, Elasticsearch, Doris | Fast enough, but they are servers with gigabytes of memory. No files on S3. (F14) |
| GreptimeDB, OpenObserve | Data on S3, but text search is 100x or more slower. The index only narrows the files, then the engine reads the text again. (F14) |
| Framework stores (Mastra's DuckDB store) | No text search on input and output. (F6) |
| Braintrust, LangSmith, Logfire | Each built its own engine. All are closed. (F11, F13) |

The gap: **no open tool is fast at all three jobs, needs no cluster, and keeps its data on S3.**

## 3. Who uses it

| user | what they want | how Magpie fits |
|---|---|---|
| **A. Agent developer** | See and search their own runs while they build. No setup. | `npm install`, then open a folder. |
| **B. Platform team** (a company that builds an observability product, or an internal one) | A storage engine for their traces that can search text, work on whole traces and add up numbers. | The Rust crate or the Node package as their storage, or `magpie-server`. |
| **C. Team in production** | Many app instances send traces. One place to search. Cheap storage. | `magpie-server` takes OpenTelemetry (OTLP), writes to S3, answers queries. |

**Magpie is for any company, not for one framework** (decision by Anurag, 2026-11-29). The doors in:
- **OpenTelemetry (OTLP).** The standard way to send traces. Any app or framework that sends OTLP can use `magpie-server` with no code for that framework.
- **The library.** `magpiedb`: a Rust crate, an npm package and a PyPI package with one name. An app or a platform puts the engine inside its own process.
- **Framework adapters** are thin and optional. `bindings/mastra` is the first one: a check that the engine fits a real framework's storage tests. It is not the main door, and more adapters come only when users ask.

We learn from how other products keep traces (Langfuse, LangSmith, Datadog, Braintrust, Phoenix, Mastra; FINDINGS F6, F11, F13) to check that our data model and queries are the right ones. We build our own engine.

C needs the server and S3, which are the highest risks.

## 4. What makes Magpie different

We do not compete on the index. Quickwit and Magpie both use Tantivy. We compete on the shape of the product.

| | Quickwit | SQLite + FTS5 | ParadeDB | Magpie |
|---|---|---|---|---|
| how you run it | cluster | inside your app | Postgres server | inside your app, or one server |
| built for | logs | anything | anything in Postgres | agent traces |
| trace queries ("any span has X and another has Y") | no, client-side merge | slow (196 ms to 1.1 s) | yes (11 to 212 ms) | built in |
| sums over spans | yes | slow | yes | yes, with a text filter in the same query |
| span updates (start, then end, then a late score) | no | yes | yes | yes (milestone M2) |
| files on S3 | yes | no | no | yes (milestone M5) |

Our bet: most teams that build agents do not want to run a search cluster. They want a trace store that works in one process and can move to S3 later.

## 5. The product, in parts

One engine. Three ways to use it. Same file format everywhere.

```
                       +----------------------------+
 your app (Node)  ---> | magpiedb (npm, napi-rs)    |---+
 your app (Python)---> | magpiedb (PyPI, pyo3)      |   |
 frameworks       ---> | thin adapters (optional)   |   |      +-------------------+
                       +----------------------------+   +----> | magpiedb (crate)  |      local disk (cache)
                                                        |      |   (Rust, Tantivy) | <--> S3 / MinIO / GCS
 OTel SDK / Collector --> magpie-server (OTLP in,       |      +-------------------+      (durable home)
                          HTTP query API out) ----------+
```

| part | what it is | who needs it |
|---|---|---|
| `magpiedb` | Rust crate. The engine: schema, write log, segments, merges, queries, S3. | everyone |
| `magpiedb` (npm) | Node package, prebuilt for macOS and Linux (`bindings/node`). | A, B |
| framework adapters | Thin and optional. The first is `magpiedb-mastra` (`bindings/mastra`, built 2026-11-29). | users of that framework |
| `magpie-server` | One binary. Takes OTLP over gRPC and HTTP. Serves a JSON query API. One writer, many readers. | C |
| `magpiedb` (PyPI) | Python package (`bindings/python`, built 2026-11-29): every Node call, the same JSON shape; `import magpiedb`. Not on PyPI yet. | A, B |
| `magpie` CLI | `magpie query`, `magpie stats`, `magpie compact`. For debugging. | everyone |

**Why a server exists at all.** The engine allows one writer per store (D4). In production, many app instances write. They need one process that takes all spans and writes them. That is `magpie-server`. Readers can be many processes that open the same S3 bucket read-only.

**What we do not build:** a web UI, our own query language, our own index, LLM features, a hosted service. (PLAN.md has the full list.) Magpie is the storage under trace UIs: your own, Grafana, or a framework's UI.

## 6. Ways to run it

| mode | writer | readers | storage | for |
|---|---|---|---|---|
| 1. Local | the app | the app | local folder | A, B |
| 2. Local + S3 | the app | the app, plus any process that opens the bucket | local folder is the cache, S3 is the home | B, small C |
| 3. Server | `magpie-server` | the server, plus read-only processes | S3 is the home | C |

Modes 2 and 3 use the same files. You can start in mode 1 and move to 3 with no migration.

## 7. Data model

| concept | meaning |
|---|---|
| **Store** | One folder or one S3 prefix. One writer at a time. |
| **Span** | One unit of work. Fields are in PLAN.md "Data shape": ids, times, kind, model, user, tokens, cost, error, input, output, attributes. |
| **Trace** | All spans with the same `trace_id`. Stored next to each other on disk (F4). |
| **Score** | A number or label on a span or trace, often added later (human feedback, an eval). |
| **Segment** | An immutable file set (Tantivy). Never changes after it is written. |
| **Manifest** | The one file that says which segments are live. Readers start here. |
| **Write log** | Spans accepted but not yet in a segment. Replayed after a crash. |

Derived fields are computed at write time: total tokens, cost, has-error, span count per trace (D3).

**Input formats:** OTLP spans with OpenTelemetry GenAI attributes, and a plain JSON span. The GenAI conventions are still marked "Development" in OpenTelemetry. So the mapping lives in one module, and it has its own version.

## 8. Public API (the contract)

Node first. Every method maps to one of the 8 benchmark queries, so the benchmark tests the API.

The real calls (built, `bindings/node/README.md` and `index.d.ts`; S3 options are not built yet):

```ts
const store = await Store.open('./traces', { durability: 'disk' })

await store.upsert(spans)                       // a span written at start and again at end replaces itself
await store.writeScores([{ traceId, name: 'helpful', value: 1, at: Date.now() }])

await store.search({ filter: { text: { phrase: 'refund policy' }, kind: 'tool_call' }, sort: 'newest', limit: 50 }) // Q2
await store.count({ text: { words: 'refund' }, kind: 'tool_call', from })                                          // Q1, Q3, Q8
await store.getTrace(traceId)                                                                                      // Q4
await store.findTraces({ filter: { userId }, anySpan: [{ kind: 'tool_call', hasError: true },
                                                       { model: 'gpt-x' }], sort: 'newest', limit: 50 })           // Q5, Q7
await store.aggregate({ filter: { from }, groupBy: { field: 'model' }, metrics: ['totalTokens', 'costNanos'] })    // Q6
const page = await store.findTraces({ sort: 'newest', limit: 50, previewChars: 200 })                              // Q17: a page with previews
await store.findTraces({ sort: 'newest', limit: 50, previewChars: 200, cursor: page.nextCursor })                  // the next page, no offset
await store.findSessions({ filter: { userId }, limit: 50 })                                                        // Q13: sessions with sums and previews
await store.getSession(sessionId)
await store.close()
```

`magpie-server` (built, `crates/server/README.md`) serves the same operations as JSON over HTTP, with the same field names: `POST /v1/search`, `/v1/count`, `/v1/traces/find`, `/v1/sessions/find`, `/v1/aggregate`, `/v1/scores`, `GET /v1/traces/:id`, `/v1/traces/:id/scores`, `/v1/sessions/:id`. It has API keys per tenant (read and write rights) and TLS (D34).

## 9. Repos

**One repo now: `magpie`.** It is a monorepo.

```
magpie/
  crates/core/        magpiedb
  crates/server/      magpie-server
  crates/cli/         magpie CLI
  bindings/node/      magpiedb
  bench/              the benchmark (already here), runs in CI
  docs/
```

Why one repo:
- The file format is shared by all parts. One repo means one version of it.
- The benchmark must run on every change (D12). It is easier when the engine is in the same repo.
- The server is a thin layer on the core. A second repo would split one change into two pull requests.

**Outside this repo:**
- Framework adapters stay in `bindings/` here. If a framework wants to own its adapter, it can take a copy.
- Split the server into its own repo only if it grows its own release cycle. Not before.

## 10. Milestones

Each milestone ends with something a user can run, and a check that fails if it is broken. The step numbers are from PLAN.md.

| milestone | goal | build (PLAN steps) | done when |
|---|---|---|---|
| **M0** research | Know the gap and the base | done | FINDINGS F1 to F14 |
| **M1** engine on one disk | Write, search, sum, get traces through our own crate | 1, 2, 3, 7 (manifest and file interface on local disk only) | The 8 checks pass through `magpiedb`. Times are within 10% of `bench/tantivy`. Disk size is reported for LZ4 and zstd. |
| **M1.5** trace-native core | Make the engine our own, not a thin layer (section 15) | T1 to T5 in section 15 | Live, interleaved start/end traffic with late scores gives the same 8 answers as a whole-trace load. Q4 and Q7 within 2x of today. |
| **M2** safe and correct | No data lost, spans can update | 4, 5, 6 | Kill the process 100 times during ingest: no lost or double spans. Start/end events give the same answers as whole spans. A 30-minute run stays bounded in memory and segments. |
| **M3** easy to adopt | Any app can use it in minutes | 9 | `npm install magpiedb` works on macOS and Linux. One JSON shape for queries in every package. A Python package. A developer adds it to an app and searches prompt text in under 10 minutes. |
| **M4** server | Many apps send traces to one place | 10, plus `magpie-server` | A real agent run, sent with a standard OTel SDK, is searchable through the HTTP API. First real prompt data goes into the benchmark. |
| **M5** S3 | The main promise | 8 | Cold open and cold query times on MinIO and real S3 are in FINDINGS. A second process opens the same bucket read-only and gets the same answers. |
| **M6** public | Others can use and check it | 12 | README with the method, the numbers and the limits. Someone else runs `bench/` and gets numbers of the same shape. |
| **M7** what companies expect | The features most trace products have (FINDINGS F22) | ANU-34, ANU-37 to ANU-47 | Tenants, retention, deletes by user and session, sessions, cursor paging, percentiles and time series, a filter language, score sums, PII masking. Benchmark checks Q12 to Q19 pass or show `n/a` with a reason. |

**Order changed from PLAN.md:** the packages (M3) and the server (M4) come before S3 (M5). The file rules that S3 needs (immutable segments, manifest, one file interface) are still built in M1. So the slow work moves later, and the hard-to-change decisions stay early. Framework adapters (PLAN step 11) are optional and not a milestone.

## 11. M1 breakdown and status (2026-11-28)

| # | task | status |
|---|---|---|
| 1.1 | Cargo workspace, CI | Done. `.github/workflows/ci.yml` runs the tests and the 8 dev checks on Linux and macOS. Not run on GitHub yet (not pushed). |
| 1.2 | Span schema, `sstable` dictionary, derived fields | Done. The schema must grow: section 15. |
| 1.3 | `Store::open`, `write`, `commit`, one writer thread | Done. A second writer is refused. Read-only processes work. |
| 1.4 | Manifest and file interface | Partly. Tantivy's `meta.json` is the list of live segments. Since 2026-12-03 (gate D of the upgrade design, F76): the format version is in both commit payloads and in the record `store.json`, and every open (also of S3) refuses another number before it changes a byte; three fixture stores of the current format are in `testdata/stores/` (format 14 since disk stage 2, D-s2-7, F87; format 13 before, D282, F80: each time made again, with the same expected answers). The `object_store` interface is dropped from M1: the review showed that local reads must stay on mmap (F2 speed depends on it); S3 goes behind a cache in M5. |
| 1.5 | Queries: search, count, get_trace, find_traces, aggregate | Done. Each of Q1 to Q8 is one call. |
| 1.6 | Benchmark on `magpiedb` | Done. 8 of 8 correct on dev, small and heavy. Within 10% of raw Tantivy except text queries, which pay for the `sstable` dictionary (F15). |
| 1.7 | Zstd | Done. 17 to 29% less disk, same speed. Now the default. |
| extra | Model test, crash, concurrency, big spans, soak, max write rate | Done (F15). 5 bugs found and fixed. |

## 12. Decisions you must make

| # | decision | options | my pick |
|---|---|---|---|
| P1 | License | Decided by Anurag, 2026-11-29: **Apache-2.0** (`LICENSE`). Companies can adopt it without a long legal review, and platform teams can build on it. The cost: a cloud company may sell Magpie as a service without sharing its changes. | done |
| P2 | First user | Decided by Anurag, 2026-11-29: any company. The doors are OpenTelemetry and the library. Framework adapters are optional (section 3). | done |
| P3 | Name | Decided by Anurag, 2026-11-29: **Magpie**. `magpie` is taken on crates.io, npm and PyPI, and the npm scope `@magpie` belongs to someone else. So the name in all three is `magpiedb` (free on 2026-11-29): the crate, the npm package (with `magpiedb-<platform>` binaries, no org needed) and the PyPI package. The server crate stays `magpie-server`. The Mastra adapter is private and never published. Check in ANU-14. | done |

## 13. Risks

| risk | how we find out | when | if it happens |
|---|---|---|---|
| Span updates do not fit Tantivy (no update in place) | M2 update test | M2 | Stop condition in PLAN.md. Rethink before M3. |
| Cold S3 queries are too slow | M5 times | M5 | Magpie becomes "local with backup to S3". Say so in the README. |
| Quickwit or the Tantivy team ships an embedded trace mode | Watch their releases | always | Our gap gets small. M3 (a real user) protects us more than speed does. |
| Companies do not trust a new storage engine | They ask for proof | always | Every number, crash test and benchmark is public, and anyone can run them (M6). |
| Real prompts behave unlike our fake data | First real data | M4 | Run the benchmark again on real data. Update FINDINGS. |
| The OTel GenAI conventions change | Their releases | always | The mapping is one module with its own version (section 7). |

## 14. Success

| milestone | sign that it works |
|---|---|
| M3 | A developer adds Magpie to an app and searches prompt text in their traces in under 10 minutes. |
| M4 | One team runs `magpie-server` with real traffic for a week. |
| M5 | A cold query from S3 takes under 5 s. A warm query is as fast as local disk. |
| M6 | People outside the project run the benchmark and get the same shape of results. |

## 15. Foundation check after M1: what makes Magpie its own engine

**The honest state.** M1 works: correct, crash-safe at commit level, as fast as raw Tantivy on most queries (F15). But an independent review said, and we agree, that it is a thin layer: a schema and a few collectors on Tantivy. A good team could copy it in a week. Building the Node package and the Mastra adapter on it now would put a thin product in front of users, and every schema change after that breaks their files.

**Should we write our own index instead of Tantivy?** No. The index (word lists, columns, compressed text blocks) is the part that is already solved, and Tantivy was the fastest of 15 engines (F2, F14). Writing it again costs years and makes nothing new. Databases that matter do the same: CockroachDB on Pebble, many search products on Lucene. What is ours must be what no one has built: **the trace model on top of the index.**

**What makes it ours (M1.5, before M2 and M3):**

| # | build | why | what it fixes |
|---|---|---|---|
| T1 | **Span key and upsert.** `trace_id + span_id` is unique; a write replaces the old version in the same commit. | Retries, write-log replay and start/end events must not double a span. | Duplicates (review bug 4). Base for span updates (PLAN step 6). |
| T2 | **Trace document.** One summary per trace, kept by the writer: start, end, root name, user, session, span count, token and cost sums, has-error, the set of models, kinds, tool names and tags. | Most trace questions ("traces of user X", "traces with an error and model Y", "most expensive traces") become one lookup, not a join over spans. | Traces with no root span become visible. Q5 and Q7 stop growing with the number of spans. |
| T3 | **Score documents.** A score (name, value, source, time) on a span or a trace, added any time. | Evals and human feedback arrive later than the trace. | Late scores (O6). |
| T4 | **Trace-clustered layout under live traffic.** Spans of a trace stay together even when many agent runs write at the same time. | Today traces stay together only because the benchmark writes one trace at a time (review). | Q4 and Q7 speed with real traffic. |
| T5 | **A complete agent schema.** Span status, events, tags, service and environment, indexed JSON attributes; a text tokenizer that keeps long tokens (hashes, ids) and handles Chinese and Japanese; the format version inside the commit payload. | Mastra and OTel filter on these. Each one added later is a file format break. | Review bugs 2, 5, 7. |

**New benchmark scenario (the test of the claim):** many agent runs written at the same time, each span sent as "start" and then "end", scores added later. The 8 checks must give the same answers as the whole-trace load, and Q4/Q7 must stay within 2x of today. If T1 to T4 cannot do that, PLAN.md's step-6 stop condition applies: Tantivy's no-update model does not fit traces, and we rethink.

**The hard design question inside T2:** a trace summary changes while the trace runs. The plan: the writer keeps open traces in memory (protected by the write log, M2), and writes the summary when the trace has been quiet for a while; a late span or score replaces the summary (T1). Section 13's update risk is tested here, early.

**Order after this:** M1.5 (T1 to T5 + the new scenario), then M2 (write log, commit timer, byte limit at ingest), then M3 (Node + Mastra).

### M1.5 status (2026-11-28): done, measured in F16

| # | status |
|---|---|
| T1 span key and upsert | Done. `upsert`, `delete_trace`. `write` stays the fast append path. |
| T2 trace document | Done. Cross-span query 24 ms to 1 ms. Traces with no root are found. |
| T3 scores | Done. Late scores, replace by key, filter traces by score. |
| T4 clustered layout | Built as an option (`cluster_by_trace`), **off by default**: it made no clear difference in the update test and costs write speed. Trace queries read summaries, so they do not need it. |
| T5 schema and tokenizer | Done: status, tags, service, environment, events, attribute filters, Chinese and Japanese, long words, format version in the commit. Later (F30): Thai, Lao, Khmer, Burmese, Korean, marks, three case rules. |
| new scenario | Passed: live interleaved start/end writes with late scores give the same 8 answers. Q4 and Q7 are within 2x of the whole-trace load. |
| scale | 98 GB (3.9 million spans of 25 KB) and 100 million spans of 1 KB, on one laptop: all answers correct, milliseconds. 1 billion spans of 1 KB in one store on one AWS c6gd.8xlarge (synthetic data): all 17 checked answers right, 786 bytes per span, a whole trace in 8 ms, top 10 users by cost 19 s; the load slows from 41,000 to 11,000 spans/s as commits grow (F106). |

**Is it still a thin layer?** Less so. What is ours now: the trace summaries and their planner, the update model with the memory of open traces, the "newest N" collector, the tokenizer, the merge sizing. What is still Tantivy's: the index itself, on purpose.

### M2 status (2026-11-28): done, measured in F17

Write log with three durability levels, a writer thread with a commit timer, and a memory bound. 130 `kill -9` runs lost no acknowledged write. The tests found 6 bugs on the way, one of them in Tantivy; all are fixed or worked around. Open from M2: one shared disk flush for callers that arrive together (ANU-20), and the 30-minute run (ANU-9).

### M2.5 status (2026-11-29): done, measured in F18 and F19

| item | status |
|---|---|
| Summaries in their own index (ANU-10) | Done. Bulk load back to M1 speed or better: heavy 43.3 s (110 MB/s, M1: 105), small 57,000 spans/s (M1: 59,900). |
| Joins on trace numbers (ANU-11) | Done. Q9 on 100 M spans: see F18 scale table. |
| Saved sums (ANU-12) | Done. Q6 on small data 4.6 to 0.28 ms; on 100 M spans: F18 scale table. |
| One drive flush per commit point | Done. Live commits about 165 to 100 ms on macOS. |
| Real prompt data (ANU-13) | Done (F19): two public data sets, all 8 checks pass, no large difference from synthetic text. |
| 100 M load back to 100,000 spans/s (ANU-28) | Done (F21): the store's own commits came five times too often (D22), and a new merge rule caps segment sizes (D23). 100 M spans: 1,461 to 956 s; Q9 24 to 18 ms, Q10 26 to 17 ms. Open: big-span query mix 12% slower (ANU-36). |

**M3, M4, M5: first parts built (2026-11-29).**
- Node package (ANU-15): built and tested, not published. Publishing needs the name and license (ANU-14, then ANU-23).
- Mastra adapter (ANU-16), the first optional framework adapter: span and trace methods of Mastra's `ObservabilityStorage`; Mastra's own main observability test suite passes 72 of 72, word search works through `querySpans`. Logs, metrics, scores and feedback are not built (`bindings/mastra/README.md`).
- Server (ANU-17): OTLP in over HTTP and gRPC, JSON queries out, GenAI mapping v1. Tested with the OpenTelemetry JS SDK and a fake agent run (no real model).
- S3 (ANU-18): research and a prototype (`docs/S3.md`, `crates/s3`, F20). Not in the core yet (ANU-25).
- Server hardening for the first release (ANU-84, 2026-12-03): built, not merged; two rounds, the second after a review that found seven gaps (all fixed). Cross-site writes refused on both ports, DNS rebinding refused with no keys, OTLP requests counted before they are decoded and copied, errors that never quote the request, writes that take a place before their body is read, deadlines and a cap for slow clients, a graceful gRPC age (D260 to D270, F78). A third round capped the length of one list (D271): the long lists that the macOS allocator kept are refused before the decode (F78). Three more reviews closed holes in the decode count (D272 to D276): an OTLP/JSON body is now counted by what each object becomes, its spans before the decode, and the array form of a struct is refused; a list of one item counts its whole first block (JSON and protobuf); an ordinary batch up to the 16 MiB body limit fits the memory budget (not spans dense with int arrays: above about 13 MiB). Open: queries take no place and have no work budget; the modes of new files are another builder's part.
- Viewer and demo (ANU-83, 2026-12-03; viewer v2 2026-12-04): built, not released. `magpie-server` serves a read-only web viewer at `/`: since 2026-12-04 a React app (`web/viewer/`, built into the binary; D-ui-1 to D-ui-7) with the Paper design: search with a syntax and filter chips, a summary strip (failed, typical time, slow 1 in 20, tokens, cost, bars in time; `POST /v1/traces/stats`), the trace list, the span tree with a timeline, the span with Messages / Raw / Attributes and a search inside it, sessions, store size, light and dark. v1 (plain HTML, D230) is deleted. Open: review, then merge; `scripts/demo.sh` runs a demo on sample data in one command, a `Dockerfile` builds a local image (D232), and `docs/DEMO.md` is a 10-minute demo script. The framework setups in `crates/server/README.md` are from each project's docs; the Vercel AI SDK and LangChain ones were run against Magpie with a fake model, the OpenAI Agents SDK and Mastra ones are not tested.
- SDK batches (ANU-87, 2026-12-05): built on branch `t3/anu87-sdk-batch`, not merged. With the default flags, an OpenTelemetry SDK's full batch (512 model calls of 50 KB, about 26 MB) was refused (`413`) and lost; now the largest request is 64 MiB, the OTLP spec's default, over HTTP and gRPC (D341, F99). 16 such batches at once took the server to 1.0 to 1.3 GB. Open (ANU-81): the spans that one request maps to are not in the memory budget.
- Server downloads (launch item 14a, 2026-12-05): merged (F96). Workflow `server-release` (manual) builds `magpie-server` for macOS arm64 and x64 and Linux x64 and arm64 (glibc 2.17), packs `.tar.gz` archives with `SHA256SUMS`, and an image for amd64 and arm64; only with `publish=true` from the release tag it uploads them to a draft GitHub Release and pushes `ghcr.io/intojhanurag/magpie-server`. macOS arm64, Linux arm64 (in CentOS 7) and the arm64 image run and pass their tests on this Mac (F96); the other three wait for a dry run on GitHub.
- Disk, stage 2 of the disk plan (2026-12-04): built on a branch, not merged. Schema 14: the word lists and word places (`.idx`, `.pos`) of both indexes are packed in blocks of 16 KiB with zstd 1, and new segment files give back the disk blocks macOS kept past their end; every answer checked is the same; `small` 9.0% and `real-wildchat` 8.4% fewer file bytes, 15% and 12% less allocated disk (F87, D-s2-1 to D-s2-10). The speed is NOT measured yet: it stays the default only after a quiet-machine comparison with `main`.
- A full disk (the user review of 2026-12-04, findings F2 and F3; F98, D-FULL-a to h): built, not merged to `main`; a review by another model is done and its three faults are fixed; the branch holds `main` of `6a9febc` (2026-12-05: store number 14, gate 5, gate 4c, the S3 work, the test on EC2), and the suites, the crash test and the S3 tests on a local MinIO pass on its code (F98, section 7). The fix of D322 (a refused delete by filter) is on the same branch and agrees with gate 5 (F97, section 8). A store keeps a reserve of free space on its volume and refuses new spans and scores before the disk is full (`503`, `DISK_FULL`); queries, deletes, the retention and the purge go on, and writes pass again when there is room, with no restart. `/healthz` and the log say when writes are refused. A writer that failed all the same is opened again by the server, and a server starts read-only on a full disk. Tested with disk images on macOS only (the limits: F98, section 9).

**Next, in this order:**
1. ~~M2: write log, write queue, byte limit.~~ Done.
2. ~~M2.5: summaries index, joins on numbers, saved sums, real data.~~ Done.
3. Decisions for Anurag: ~~license and name (ANU-14)~~ Apache-2.0 and Magpie, decided 2026-11-29; the Tantivy bug report (ANU-21).
4. M3: publish the Node package (ANU-23), ~~one JSON shape (ANU-26)~~ done 2026-11-29 (D24), ~~a Python package (ANU-33)~~ built 2026-11-29 (D27; not on PyPI yet).
5. M5: ~~S3 in the core (ANU-25), read-only stores at one commit (ANU-27)~~ done 2026-11-29 (D26; checked for correctness on MinIO, `docs/S3.md`), then real S3 (ANU-24).
6. ~~Research: how other products keep and query traces (ANU-31)~~ done (F22). M7, in this order: ~~the benchmark checks Q12 to Q19 (ANU-47)~~ built (F23); ~~percentiles, error counts, top-N (ANU-41)~~ built (D29); ~~tenants (ANU-34)~~ one store per tenant in the server (D30, F25); ~~API keys and TLS in the server (ANU-52)~~ built (D34); ~~sessions (ANU-39)~~ built (D31); ~~cursor pages and list previews (ANU-40)~~ built (D32, D33); all three checked in F26 and timed in F27 (ANU-50, done). ~~Segments in time order (ANU-35) and lists that stop early (ANU-56)~~ built (D35, D36, F29): on 100 M spans page 1 of the trace list takes 1.3 ms (12.5 before) and the 8-thread mix does 1,879 queries per second (708 before); sums over a time range on small data are 12 to 28% slower (ANU-61). ~~Search in scripts without spaces (ANU-58)~~ built (D37, F30): Thai, Lao, Khmer, Burmese and Korean are found by pairs of characters, marks stay in their word; 16 languages have a test sentence; a word typed with no space is found as one thing (D39, F32). ~~Filters with OR and NOT, on trace totals and on the root span (ANU-44)~~ built (D38, F31). The market analysis is in `docs/MARKET.md` (ANU-55): the order of the next tickets comes from its must-have list. ~~Retention (ANU-37)~~ built (D40 to D42, F33): `drop_before` and a `retention` option in every door; on 10 M spans a drop wrote 0 documents again. ~~A time series per value and percentiles of cost and tokens (ANU-60)~~ built (D43, F34). ~~Large traces (ANU-57) and export (ANU-59)~~ built (D44, D45, F35, F36). ~~Deletes for privacy (ANU-38)~~ built (D46, D47, F37): by user, session, ids or filter, and a purge that takes the bytes off the disk. ~~Search inside a word (ANU-42)~~ built (D48, F38): `contains` and `prefix`, with no extra index. ~~Data model (ANU-43)~~ built (D49 to D52, F39): cached and reasoning tokens, time to first token, cost from a price table, search in errors; schema 7. ~~Scores for evals (ANU-45)~~ built (D57 to D60, F42): sums of scores per time and trace field, scores on a session, types; schema 8. A delete alone writes nothing again (D56, F41, ANU-65). ~~S3 as a mode of the server (ANU-67)~~ built and tested on a localhost MinIO (D61 to D66, F44); real S3 is ANU-24. The databases we compete with: `docs/MARKET.md` section 5 (ANU-68). ~~Writes into very big traces (ANU-64)~~ fixed by counts (D67, D68, F45). Disk space (ANU-69, F46): measured. Schema 12 (D210, F72) keeps no bytes that no query reads (fieldnorms, and the word index of five fields that every query reads as a range): the store is 3.3% smaller on `small` and 1.7% on `real-wildchat`, every checked answer the same; zstd 19 and one segment per index are bench options to time (D212), not defaults. ~~Previews from the trace summaries (ANU-71)~~ built (D71 to D73, F49), and the strong packing (zstd 9 in 1 MB blocks) is now the default (D74, F50): 9 to 42% less disk than before at the same write speed, 0.418 on `heavy` (Quickwit 0.413; ClickHouse 0.39 and OpenObserve 0.33 are still smaller); a read of a whole trace costs 0.3 to 0.5 ms and a page of 50 search results with previews 2.9 to 6.2 ms. ANU-72 (store and index a repeated piece once) is measured on throw-away indexes, not built (F48, F51): 8 to 14 times smaller on agent traces that hold the whole history in each call, and phrases are faster there, but a word search is 2.4 to 34 times slower, so that shape does not go into the store (D75). The shape to build on is measured (D78, F52, F54): a new piece of text stays in its span, only a piece that an earlier span of the trace holds is a pointer, and a span has a list of the words of its pointers. On throw-away indexes it is smaller than today on all seven data sets (`heavy` 0.243, real agent traces with the whole history 0.041 against 0.268), a word search takes today's time, and every text reads back equal; phrases are still 1.5 to 10 times slower where text does not repeat, which is the next bench step (1e) before the store changes. In the store so far (F56 to F68): the file format of pieces (schema 11), an exact scan search, a reference into the write log for each span that is not committed (or into a spool), the rebuild of one hour of a trace at a commit, the reads through the spans that own a piece (F67), and since change 3b-2 (F68) the pointer writer: `Options::pieces` is real (off by default). With it a store keeps a piece that an earlier span of the trace and hour holds once, as a pointer. On real stores with every answer checked it is smaller on all seven data sets (`real-lmcache` 0.19 of the store with pieces off, the full history of `real-swe-smith` 0.26, `heavy` 0.59, `real-swe-smith` 0.87, `real-lmcache-new` 0.91, `real-wildchat` 0.98, `small` 0.99). Timed on a quiet machine (F68): the load with pieces was 1.10 (`small`), 1.69 (`heavy`) and 2.60 (`real-lmcache`) times the load without. The cause is found and fixed inside the writer (F69, D170: it read the words of a whole history again for every call), with the same store and the same answers; timed again on a quiet machine it is in the rule: 1.13 (`small`), 0.99 (`heavy`), 0.79 (`real-lmcache`) (F69, D167 closed). Gate 3c is built (F75): an update that sends a text again unchanged keeps its part, so in the live scenario of the bench no hour is rewritten any more (before: 79% of the trace hours); and since gate 3d (F79) a trace that was not in the writer's memory (after a restart, or on a second import) learns its pieces again from the store at its first write: a second import of `small` rewrites no hour (88% before). Schema 13 (D282, F80) also drops the word lists of two id fields that no query read (`parent_span_id`, `tr_root_span_id`): the store is 0.9% smaller on `small` and on `real-wildchat`, every checked answer the same; a store of schema 12 is refused. Gate 4 (F70) built the fast search: every answer right on the seven data sets (1,022 queries); where a call holds its history most phrases are faster than with pieces off, elsewhere most kinds take 1 to 2.5 times as long, but a phrase next to a trace id takes up to 13 times and a long phrase on the full history up to 4.9 (rough clocks, not timed): its stop rule is hit (D187). Gate 4b (F77) built the search inside a filter (a filter with a text and a key tests only the spans of the key's list, every step paid from an allowance of the call): every answer right, but its stop rule is hit too: a phrase next to a trace id is still 4.7 times pieces off on `small`, because each call opens the columns of every segment; keeping those columns from call to call (D195, built, F77) brings it to 1.12 times on `real-swe-smith` and 0.99 on `small`, warm. The full measure on the seven data sets (F77, rough clocks): every answer right, one word next to a trace id or a user id at most 2.6 times, but a phrase next to a user id up to 14 times and a phrase next to an agent trace of about 1,000 spans up to 2.6, because the search inside a filter tests every span of a list of up to 1,024 in a segment; the first part of gate 4c is built (D301, a bounded D300, F92, branch `t3/gate-4c`): a span must have the 4 rarest words of the phrase in its word lists before the costly test, and the search starts from the rarest word when its list is shorter than the key's. On a busy machine (a direction): a phrase next to a user id 1.5 times pieces off on `small` (was 4.6 and 5.5), at most 1.5 on `real-lmcache`, but still 4.3 on `real-swe-smith`, where one query with a common word and a long user list falls back to the whole answer. Part 2 (F93): the column of trace ids is now kept from call to call (D302); the fast path no longer gives up on `small` (270 stops to 1) and less often on `real-swe-smith` (182 to 70). Left: that one query needs more steps than the limit of a call (a decision on the limit), and a long phrase next to a trace id is about 2 times pieces off because it opens word cursors again (a design for gate 4's `places`, which also serves the long phrases with no filter). D303 to D307 are on paper. Two code reviews (2026-12-03) found a wrong answer of that search (and through it a delete by a trace filter that deleted a trace that does not match), memory that was not counted, a race of two limits and charges under their work: all fixed with tests that failed first (F77, D198, D199); pieces stay off by default. Not yet good enough to turn on by default: a phrase inside a filter with a long list (gate 4b), `contains`, and `prefix` of 10 positions or more, of several words still scan (gate 5, F81: step 1 counts their limit of 16,384 words on the whole text, so it refuses where a store with pieces off and the same segments refuses, but for one case of deleted documents, D320; step 2 walks each word list once with a bound, D323, D324, and answers a `prefix` of at most 9 positions without the scan, D325: 2.8 to 4 times pieces off in a rough run, so not yet good enough), and gate 6 is built and tested but NOT timed (F102, branch `t3/gate6`, not merged; D347 to D359): the memory of pieces has byte budgets, each reserved before it is allocated: W, 128 MiB a store for the writer's pieces (the tables, the word cache, the plans, and the reload of a trace's table inside 32 MiB of it); S, 64 MiB for the scan, which now reads a text as a stream; R, 64 MiB for the reader state of the fast search. Outside the budgets, as with pieces off: the fact cache, the documents handed to Tantivy, the packed cache (16 MiB a store). The timing window of gate 6 (`docs/gate6/acceptance.md`) is not run; it decides the default of `pieces`. ~~Masking of private data at ingest (ANU-46)~~ built (D77, F53): a policy of rules (five built-in rules, regexes, attribute paths to drop) in every door, applied before the write log, so no file of a store holds the original; counts per rule, `magpie-server --mask` and `mask-test`. With 10 rules a load takes 0 to 10% longer (D79, F55); one policy for all tenants. Then fewer threads per store (ANU-51). ~~Import of old traces (ANU-32)~~ built (D53 to D55, F40): `magpie-server import`, three formats, written in time order.
7. Optional, when users ask: the rest of the Mastra adapter (ANU-29, ANU-30), adapters for other frameworks.


