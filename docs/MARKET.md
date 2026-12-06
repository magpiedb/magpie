# Market: what AI observability and evals need, and what Magpie must do

**Status: SECOND-HAND for every fact about other products** (their public docs, repos and issue lists, read on 2026-11-29; no product was run, except the fair race in the first table of section 5, F105). **Checked in our code for every "Magpie today" cell** (2026-11-29). Ticket ANU-55. This file is kept up to date: change it when a feature ships or a product changes.

The four research reports with every link are in `docs/market/`:

| report | what is in it |
|---|---|
| `1-ingest-view-numbers.md` | getting data in, looking at data, numbers: 31 features x 10 products |
| `2-evals.md` | scores, datasets, experiments, judges, human review: 36 features x 15 products, and the data model of each |
| `3-prompts-rules-selfhost.md` | prompt tools, rules that companies need, self-hosting, prices and limits |
| `4-usage-and-complaints.md` | how much each product is used; 97 public complaints in 8 themes |
| `5-databases-1-agent-trace-stores.md` | the databases we compete with, part 1: stores made for agent traces (NightsWatchDB, IMBH, Zenith and others), and the closed stores of trace products (read 2026-11-30) |
| `5-databases-2-general.md` | part 2: general databases used for traces (ClickHouse, chDB, Postgres, DuckDB, SQLite, Elasticsearch and others) |
| `5-databases-3-search-on-s3.md` | part 3: search and observability engines with data on S3 (Quickwit, ParadeDB, GreptimeDB, OpenObserve, LanceDB, Tempo), and how each keeps data on S3 |
| `5-databases-thread.csv` | 28 stores that people named in a public thread on X about where to keep agent traces (a list from Anurag; its counts are of that thread, not market share) |
| `6-disk-space.md` | how the smallest stores keep text small, and the techniques that could make Magpie the smallest (read 2026-12-01; ANU-69): Quickwit's doc store settings, how NightsWatchDB keeps a message once, compressed log stores, smaller word indexes |
| `7-agent-trace-data.md` | public data sets of real agent traces to test disk space on (read 2026-12-01; ANU-72): which hold the full message list per model call, which have real times, licenses; what instrumentation libraries record by default |
| `8-pii-masking.md` | how 12 products mask or drop private data in traces, and where (app, collector, server); rule sets for secrets and PII and their limits; design choices for masking at ingest (read 2026-12-01; ANU-46) |
| `9-rival-settings.md` | for a fair re-run (ANU-70; read 2026-12-01): for each other engine, the settings its own docs recommend for disk size, phrase search, sums and loads, next to what our harness does today, and which caches to turn off. Research only: nothing was run |
| `10-rivals-public-voice.md` | what users say in public (GitHub, Hacker News, Reddit; read 2026-12-01; ANU-68) about the databases we compete with: pains with a count of sources, strengths not to attack, what is said about the disk cost of LLM traces, switching stories, the words users use, trust signals |
| `11-upgrade-and-takeover.md` | for two foundation tasks (ANU-73; read 2026-12-02): how other stores move to a new file format with no export and import, and how a second machine takes over a store with one writer on object storage with no two writers (fencing; what S3, MinIO, R2 and GCS give for a conditional write). 83 public sources. Research only: nothing was run, nothing is decided |

**The 10 products:** Langfuse, LangSmith, Braintrust, Datadog LLM Observability, Arize Phoenix, Opik, Helicone, Laminar, Weave, MLflow. "7 of 10" below means 7 of these. The evals report also reads 5 eval tools (Promptfoo, DeepEval, Ragas, OpenAI Evals, Inspect AI).

**How to read "Magpie today":** yes = built and tested; partly = some of it, the gap is named; no = not built. Magpie is the store, not the screen: for each feature we ask what the store must do.

## 1. Who is used

- **Top:** LangSmith (94.6 M PyPI downloads a month, pulled up by every LangChain install) and Langfuse (31.2 M a month, 37,973 stars; first among the open products).
- **Middle, order not sure:** MLflow tracing, Braintrust, Phoenix, Opik, Laminar. **Bottom:** Weave, Helicone. Datadog has no public number.
- **Changes in the last 18 months:** Langfuse now belongs to ClickHouse (2026-01), Helicone to Mintlify (2026-03, in maintenance mode), Weights & Biases to CoreWeave (2025-05).

## 2. What users complain about

97 public sources (issue lists, discussions, Hacker News; Reddit could not be read). The counts show where users can speak in public, not which product is worst: Langfuse has 36 of the 97 because it is the biggest open product.

| theme | sources | an example | what Magpie has to prove | Magpie today |
|---|---|---|---|---|
| Self-hosting is heavy | 23 | Langfuse needs 6 parts and has "no plans to create a lightweight mode"; upgrades with long data moves | one process, small memory, a stable file format | yes for one process (7 MB per open store, F25). Upgrade path between schema versions: no (a new schema refuses an old store). Since gate D (F76): every open, also of S3, refuses a store of another format version before it changes a byte, so release 1 can be upgraded later |
| Slow search, filters, dashboards | 21 | a 35 s timeout at 63 M rows; advice ">=128gb memory"; text search wrong for Thai | fast lists and sums at that size; search right in every language | yes for speed on synthetic text (100 M spans: the newest 50 spans with a word 1.9 ms, a phrase count 0.6 ms, page 1 of the trace list 1.3 ms, F29; 1 B spans on one AWS c6gd.8xlarge: 67 ms, 179 ms and 11 ms, every answer right, F106). Against 13 other engines on one AWS machine (F105, `small`, `real-wildchat`, `heavy`): the fastest median on Q2, Q6 and Q8, and on Q7 on two of three data sets; slower on Q1 and Q3 (by 0.0025 to 0.023 ms), on Q4 (one whole trace, against Tantivy) and Q5 (the newest traces of one user, against SQLite). Chinese and Japanese: yes. Thai, Lao, Khmer, Burmese, Korean: yes, by pairs of characters; 16 languages have a test sentence (F30). A word typed with no space is found as one thing, in every script (F32). Word forms, text without accents: no |
| Large traces and big payloads | 13 | traces of 3,000 to 33,000 spans crash servers and screens; requests over 20 to 25 MB are dropped | a 30,000-span trace and a 30 MB span as normal cases | yes (F35): a trace of 30,000 and of 100,000 spans and a 30 MB span pass every check; `trace_spans` is a light list by cursor (6 MB of memory in pages of 1,000, against 306 MB for `get_trace` of 100,000 spans) and `get_span` gives one full span. The parent id is not a column yet. Times not measured |
| Lost or late data | 13 | a server answered OK and then dropped spans | accepted means stored | yes: write log, crash tests with 0 lost writes (F26, F29 runs) |
| Evals data hard to query | 10 | joins across sessions, traces and scores; a trace's total cost in list rows | scores, sessions and totals in one query | partly: trace filter by score, totals in list rows, sessions, filters on totals (D38), sums of scores per trace field (D57, F42) |
| Deletes and retention | 7 | deletes of 1,000 per call with no status; hand-made rules in ClickHouse | a delete with a count and a stated time; "keep N days" | yes: deletes by user, session, ids or filter with a count, final when the call returns; the bytes go with `purge_deleted` (F37); "keep N days" (F33). Times not measured |
| Export and lock-in | 6 | 28 hours to pull 29 M rows by API | all rows of a filter as plain files | yes (F36): JSON lines by filter and time range, as a stream, in the library, Node, Python and HTTP; the file loads back. Times not measured |
| Cost of hosted plans | 4 (weak) | | | not a proven theme |

## 3. The feature map

### A. Getting data in

| feature | products | what the store must do | Magpie today | ticket |
|---|---|---|---|---|
| OpenTelemetry (OTLP) over HTTP | 9 yes, 1 partly | take spans in any order, the same span twice, without a second copy | yes (HTTP and gRPC; `upsert`; partial success) | |
| Attribute names: `gen_ai.*` (8), OpenInference (6) | 8 and 6 | copy the known names into fixed fields; keep the rest; filter on any path | yes for `gen_ai.*`, OpenInference and Vercel AI SDK names (mapping v1) | |
| SDKs and framework hooks | 10 | a span at its start and again at its end; late scores | partly: Rust, Node and Python libraries; frameworks only through OpenTelemetry | |
| Own gateway or proxy | 7 | many one-span traces at a high rate | not ours (the store part: yes) | |
| Import of old data | 1 yes, 5 partly | old spans in any time order, without slowing time filters | yes (D53, F40): `magpie-server import` reads Magpie export lines, OTLP files and LangSmith runs in any order and writes them in time order. No Langfuse mapping. Open: old data into a live store; times | |
| Ingest rate limits per customer | 3 document them | count spans and bytes per tenant per minute at low cost | no | new |
| Size limits | 5 document them: 5 MB per request to 20 MB per span | take 20 MB spans and 25,000-span traces; say where the cut is | partly (see theme "large traces") | ANU-57 |
| Images and audio kept apart from the text | 7 | a blob with id and type, a pointer in the span; never base64 in the text index | no: text is indexed as sent | new |

### B. Looking at data

| feature | products | what the store must do | Magpie today | ticket |
|---|---|---|---|---|
| Trace tree and timeline | 10 | all spans of a trace by id, small fields only; the full text of one span in a second call | yes (D44, ANU-57): the span list of a trace without text, and one span by id. The read-only viewer of `magpie-server` draws the tree and a timeline from them (D230) | ANU-57 |
| Word search over inputs and outputs | 5 yes, 3 substring only | words and phrases, newest first, in a time range, with other filters | yes | |
| Substring search | 4 | a second search mode | yes (D48, F38): `contains` and `prefix`, read from the word list of each segment, no extra index; not byte-exact; a limit of 16,384 matching words for a text of several pieces. Times not measured | ANU-42 |
| Search in metadata and errors | 3 of 11 (F22) | index those texts too | partly (D52, F39): `errorText` searches error messages (words, phrase, contains, prefix). Attribute values: exact match only | |
| No cut of the indexed text | LangSmith keeps 2,000 tokens per field, Datadog 20,500 characters | index all text, with a test | yes (F15, F16) | |
| Filters by metadata, tag, user, session, time, errors, score | 10 | fast, with cursor pages; "root span has X" and "any span has X" | yes; the root span: `root` (D38) | |
| Filters by cost, latency, tokens of a trace; OR and NOT | 10 have filters; 3 have SQL; 2 have no OR | filters on trace totals; AND, OR, NOT as typed JSON | yes (D38, F31): `and`, `or`, `not` on span and trace filters; ranges of span count, error count, tokens, cost, duration. Speed of the new shapes: not measured | ANU-44 |
| Sessions | 8 yes, 2 partly | one row per session with totals and previews; its traces in time order | yes (D31) | |
| Users view | 3 | top users by cost in a time range; the traces of one user | yes (0.6 s at 100 M spans, 19.4 s at 1 B on one c6gd.8xlarge, F106; slow: ANU-53) | ANU-53 |
| Agent graph | 3 | parent ids and span links | partly: parent ids; no span links | |
| Saved views, shared links, compare two traces | 5, 4, 1 | a stable JSON form of a query (D24); nothing more | not ours | |
| Comments on a trace | 5 | small records keyed by trace or span | partly: a score has a comment | |
| A label per trace that is written late (topic clusters) | 6 | a late label and a group-by on it | yes (F42): a score with a label; counts per label, grouped by time or a trace field | |

### C. Numbers

| feature | products | what the store must do | Magpie today | ticket |
|---|---|---|---|---|
| Cost per span, fixed when written | 10 have a price table; 3 say old spans keep the old cost | keep the cost as written; sum by model, user, day | yes (D51, F39): given, or computed at write from a price table (`--prices`); input and output cost apart; old spans keep their cost; sums are saved per hour, kind and model. No price list ships | |
| Usage as a map: cache read and write, reasoning, audio | 3 yes, 4 partly; cache tokens alone: 7 | sums on any key of the map | partly (D49, F39): cache read, cache write, reasoning, with saved sums. No audio or image counts | |
| Time to first token | 5 | a field per span; percentiles of it | yes (D50, F39): a field per span, a percentile, a value per trace | |
| Dashboards: a time series grouped by a field | 6 yes, 4 partly | count, sum or percentile per time bucket and per group, with any filter | yes (D43, F34): one query gives count, sums and percentiles (duration, cost, tokens) per time bucket and per value of a field, a tag or an attribute path, with any filter; `sort` and `limit` keep the top series. Per hour and per model or kind comes from the saved sums. Not built: time zones, empty buckets, two fields with no time. Speed not measured | ANU-60 |
| Percentiles | 8 | p50 to p99 of duration, cost, tokens | yes (D43, F34, F39): duration, cost, tokens, cached and reasoning tokens, time to first token | |
| Alerts | 7 | the same sum every minute, cheap | partly: the query exists; sending alerts is not ours | |
| Metrics API | 5 | one call: measures, groups, filters, top-N | yes (`aggregate`) | |
| Export | 9 yes, 1 partly; to a bucket on a timer: 3, on top plans | all rows of a time range by cursor; Parquet or JSON lines to object storage | partly (F36): JSON lines as a stream, by filter and time range. No Parquet, no export to a bucket on a timer | ANU-59 |

### D. Evals

| feature | products | what the store must do | Magpie today | ticket |
|---|---|---|---|---|
| A score on a span or a trace | 10 and 7 | its own record with the id of its target | yes | |
| A score on a session | 5 yes, 4 partly | a session as a target | yes (D59, F42) | |
| Number and label in one record; a text next to it | 5; 7 | value, label, comment | yes | |
| Score types (number, category, yes/no); a score config | 6 have a yes/no type, 7 a config | a type, so a pass rate and an average are not mixed | yes for types (`number`, `boolean`, `category`), checked at write (D59); no config object | |
| Who wrote it: a person, a judge, code, an end user | 5 keep one value per reviewer | the kind and the author apart | partly: one `source` text | ANU-45 |
| Late scores that can change | 8 | replace by target + name + author | yes | |
| History of changes | 1 (MLflow) | a pointer to the score it replaces | no | later |
| Charts of a score over time, per model or version | 8; 4 keep saved sums | average and count per label per hour or day, grouped by a trace field | yes (D57, D58, F42): count, average, percentiles and counts per label, per time bucket and per trace field or root attribute. No saved sums; times not measured | |
| Filter traces by score | 8 | with other filters, by cursor | yes | |
| Experiments: run a task over a dataset, compare two runs | 9; 8 compare, 5 show what got worse | a run id and an item id on the trace; two runs joined by item with the score difference | partly: ids can be attributes with a filter; no join of two runs | new |
| Datasets, with items made from traces | 10; 7 have versions | small records with a source trace id and a time version | no | new |
| Judges on live traces | 7 | no judge runs in a store. A feed: "traces finished since cursor C that match filter F"; "sessions quiet for N seconds" | partly: oldest-first pages by start time; no feed by arrival | new |
| Guardrails, evaluator libraries | 4 and 8 | not a store feature | not ours | |
| Annotation queues, assignments | 7 and 5 | small records; most products keep them in a settings database | not ours | |
| Feedback from end users | 9 | a score with a trace id | yes | |

The evals report ends with a proposal (marked as a proposal): four parts cover 30 of the 36 features. A wider score record covers 19 of them; experiment facts on traces 5; a feed for evaluators 3; dataset items 3.

### E. Rules that companies need

| feature | products | what the store must do | Magpie today | ticket |
|---|---|---|---|---|
| Retention the customer sets | 5 yes, 4 by plan only | delete data older than N days per tenant, on a timer; say how late it can be | yes (F33): `drop_before` and the retention option in Rust, Node and Python; `--retention` in the server, one value for all tenants. A span is gone at most 1 h 10 min after it got too old (about 2 h 10 min for a tenant with no requests). No value per tenant | ANU-37 |
| Delete one trace, and many ids in one call | 7 (1,000 ids per call in two) | by trace id, with its spans and scores | yes (F37): in the library and the server (`POST /v1/traces/delete` with `traceIds`), no limit on the number of ids | ANU-38 |
| Delete all data of one user in one call | 0 (3 in two steps) | within a stated time, with a way to check it is gone | yes (F37): one call (`delete_user`, `{"userId"}`); the check: `count({userId})` is 0, and the purge report says no deleted data is left in the files | ANU-38 |
| A stated delete time | 2: "within 15 minutes", "within 6 hours" | a number in the docs, and a test | yes (F37): gone from every answer when the call returns (tested); gone from the files when `purge_deleted` returns. The time of both calls: not measured | ANU-38 |
| Delete by filter; delete a whole project | few; most | by time range and attribute; a tenant is one folder | yes (F37): by any trace filter (a tree); a tenant is still one folder | ANU-38 |
| Mask private data before it leaves the app | 8 | a hook in the libraries | partly (F53): the libraries (Rust, Node, Python) mask with a policy of rules before anything is stored, in the process of the app. No callback of the user's own code: rules only (built-in rules and regexes) | ANU-46 |
| Mask at ingest | 4 | a place in the server write path that can change text before it is stored and indexed | yes (F53): `magpie-server --mask <file>`: built-in rules for email, card numbers (Luhn), IPv4, phone numbers with `+`, key shapes; regexes of the user; attribute paths to drop. Masked before the write log, so no file holds the original (tested). Counts per rule (`GET /v1/mask`), `mask-test` to try a policy, the same mask in `import`. One policy for all tenants. No names of people, no hash in place of a value, no mask of data that is stored already. Times: not measured | ANU-46 |
| "Do not store inputs" | 3 | counts, tokens and cost must work with empty text | yes | |
| Roles, single sign-on, audit log | 9, 8, 6 (mostly top plans) | a hard wall per tenant; keys with rights; a log of reads and deletes | partly: one store per tenant; API keys with read and write rights; no roles, no audit log | later |
| Tenant, project, environment | 3 levels are the norm | tenant = hard wall; project = a field; environment = a tag | partly: tenant and environment; no project field | new |
| Data region | 5 | the files live where the user puts them | yes | |

### F. Running it

| fact | products | Magpie today |
|---|---|---|
| Self-hosting under an open license | 6 yes, 3 with a paid license, 1 no | Apache-2.0 |
| What must run | ClickHouse plus 4 or more parts in 6 of 9; one process only in Phoenix and MLflow (both have no text index) | one process, with a text index |
| Hosted price unit | 5 per event, 3 per data size, 1 per seat | none |

## 4. The three lists

**The order inside "must have" is a proposal for Anurag to agree to.**

### Must have before launch

These are store features that most products have, or that the strongest complaints name, and that Magpie lacks or has not proven.

1. **Keep N days**: built (D40, F33, ANU-37). Old data goes as whole files. 9 of 10 have retention in some form.
2. **Deletes**: built (D46, D47, F37, ANU-38): many trace ids in one call, all data of a user or a session, by filter, with a count; the bytes go with a purge. A delete alone writes nothing again (D56, F41). Open: the cost of a purge (about the whole store), and times. No product has "delete a user" as one call.
3. **Scores for evals**: built (D57 to D60, F42, ANU-45): a session as a target, types, author, and sums of a score over time grouped by a trace field. Open: times at 1 M scores; no join of two runs by item.
4. **Data model**: built (D49 to D52, F39, ANU-43): cached and reasoning tokens (7 of 10 document cache tokens), time to first token (5 of 10), cost from a price table, search in errors. Open: text search inside metadata values; times.
5. **Filters**: built (D38, F31, ANU-44): on the cost, latency and tokens of a trace; AND, OR and NOT; the root span. 10 of 10 have filters.
6. **Substring search**: built (D48, F38, ANU-42): `{"contains": ...}` and `{"prefix": ...}`. Open: times; the word limit on real text. 4 of 10 have it.
7. **Large traces**: built and proven (D44, F35, ANU-57): 30,000 and 100,000 spans in one trace, a 30 MB span, a light list of the spans of a trace. A batch of spans costs the same for a small and a huge trace (D67, F45). Times not measured. 13 complaints.
8. **Every language**: done for search by words, characters and pairs of characters; 16 languages tested (F30, ANU-58). A run of Thai or Chinese typed with no space is found as that run (F32, ANU-62). Open: one Unicode normal form, accents, Arabic and Hebrew marks. Named in the complaints.
9. **Import in time order**: built (D53 to D55, F40, ANU-32): one command, three formats, a memory limit for new data. Open: the memory limit when stored spans are replaced; old data into a live store; times.
10. **Export**: built (D45, F36, ANU-59): all rows of a filter as JSON lines, as a stream. Times not measured. 9 of 10 export.
11. **A time series grouped by a field**, and percentiles of cost and tokens: built (D43, F34, ANU-60); speed not measured. The base of every dashboard.
12. **Real Amazon S3** (ANU-24). Built and tested on a localhost MinIO (D61 to D66, F44, ANU-67): a server that uploads and starts from the bucket, read-only servers on the bucket, one writer by lease and manifest number, cleanup. Since F88 the faults of a real service (an answer lost after the write, `503`, a slow or missing bucket) are made on purpose by a proxy in the tests; three bugs they showed are fixed; what to set up on AWS is written (`docs/S3.md`, section 7); one script runs the whole test list against a real bucket. Run once on Amazon S3 from one EC2 machine with an instance role (2026-12-05, F95): the test list passed (the fault tests need MinIO), and a deployment with 809,982 spans sent over OTLP gave every span and every checked answer back on the writer, after a restart, on a read-only server and on a new writer from the bucket only; 0.21 USD. Open: a renewal of a role's keys (not seen in a 20-minute run), a load of days, tenants; the write log is on the writer's disk.

### Should have

- Experiments: run and item ids on traces, two runs joined by item. Dataset items. A feed of new traces for evaluators.
- ~~A masking hook in the libraries and in the server (ANU-46)~~: built as a policy of rules, in the core, before the write log (D77, F53). With 10 rules a load takes 0 to 10% longer (F55). Open: a callback of the user's code, a policy per tenant.
- Images and audio kept apart from the text.
- In the server: roles, an audit log, counts of use per tenant, rate limits, export to a bucket on a timer, a project field.
- A stable upgrade path between file format versions.
- Faster sums over fields with many values (ANU-53); fewer threads per store (ANU-51); lists of the newest N that stop early (ANU-56).

### Not ours (the screen and the app on top)

- Every screen: trace tree, timeline, dashboards, playground, saved views, shared links, compare view. (`magpie-server` has a small read-only viewer for a first look and for demos, D-ui-1 (before: D230): search, a summary strip of the matching traces, the trace list, one trace with its span tree, timeline and messages, sessions. It stays that: no dashboards, no saved views, no edits.)
- Prompt management (the store part exists: a prompt name and version as attributes, with a filter).
- Judges, evaluator libraries, guardrails, a model gateway.
- Annotation queues and assignments.
- Sending alerts; single sign-on; compliance papers; hosted plans.

## 5. The databases we compete with

**Status: our own runs for every number in the first table** (the fair race on one AWS machine, 2026-12-05: `results/TABLES.md`, FINDINGS F105; the old laptop runs of F2 to F6 and F14 are in `results/TABLES-old-laptop.md`, not a comparison). **SECOND-HAND for everything else** (public pages and public source code read on 2026-11-30 by three research agents; no product was run for this section). Ticket ANU-68. Reports: `docs/market/5-databases-*.md`.

Magpie is a database. Its direct competitors are the stores that teams put under a trace tool, not the trace tools of sections 1 to 4.

### What we ran ourselves

The fair race (F105, ANU-70): one AWS m7gd.4xlarge (16 vCPU Graviton3, 64 GiB, local NVMe, Linux), one session, one engine at a time, every answer checked. Each engine ran its fair default: the best settings its own docs give for its pinned version (`bench/FAIR-RUN.md`, "The variants"), result caches off. Server engines in a container with 6 GiB and 8 CPUs each; in-process engines (Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB) with no cap. Queries: `small` (809,982 spans, 1.13 GB of made-up text), median of 7 warm runs in ms. Disk: L, the live files at rest, in MB (`~` = an API figure, not exact; `-` = not known). Lower is better. The verdict is against Magpie's default on `small`; the other data sets are in `results/TABLES.md`.

| Store | Q1 word | Q2 newest 50 with a word | Q3 phrase | Q4 one whole trace | Q5 newest traces of a user | Q6 sums per model | Q7 question on a whole trace | Q8 word + type + time | Load s | L `small` | L `real-wildchat` | L `heavy` | Verdict |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Magpie** (default: zstd 9, 1 MB blocks, format 14, pieces off) | 0.012 | 1.3 | 0.10 | 0.64 | 1.1 | 0.30 | 1.2 | 0.97 | 46.3 | 451.7 | 523.5 | 1,623.7 | |
| Magpie, pieces on (an option, off by default) | 0.027 | 1.7 | 0.29 | 0.78 | 1.1 | 0.30 | 1.2 | 1.3 | 58.3 | 463.7 | 525.2 | 1,012.3 | 38% less disk on `heavy`, 3% more on `small`; slower load (+26% on `small`) and slower Q1 to Q4 and Q8 on `small` |
| SQLite 3.50.4, FTS5 | 0.016 | 15.6 | 0.13 | **0.043** | **0.23** | 263 | 2,747 | 18.5 | 55.0 | 1,677.0 | 1,389.3 | 6,848.8 | **faster on Q4 and Q5** (also Q3 on `real-wildchat` and `heavy`, Q7 on `real-wildchat`); Magpie faster on the rest, loads 1.2x faster, 2.7 to 4.2x less disk |
| DuckDB 2.0.1, FTS | 69.4 | 79.9 | 220 | 2.4 | 3.4 | 4.0 | 31.3 | 80.1 | **12.9** | 691.5 | 1,535.4 | 1,968.5 | Magpie faster on all 8; **DuckDB loads 3.6x faster**; 1.2 to 2.9x Magpie's disk |
| Tantivy 0.27, fair schema | **0.009** | 1.7 | **0.092** | **0.023** | **0.90** | 6.3 | 49.1 | 1.1 | **17.4** | 1,036.8 | 895.6 | 4,827.7 | **faster on Q1, Q3, Q4, Q5; loads 2.7x faster**; Magpie faster on Q2, Q6, Q7, Q8; 1.7 to 3.0x Magpie's disk |
| LanceDB 0.41 | 1.6 | 35.6 | 1.6 | 1.8 | 4.1 | cannot | 145 | 7.8 | **43.0** | 802.9~ | 933.8~ | 3,531.0~ | Magpie faster on 7 (Q6 not in the engine); **loads 1.1x faster**; about 1.8 to 2.2x Magpie's disk |
| chDB 4.5.1 (ClickHouse in the app) | 5.3 | 9.1 | 6.8 | 13.1 | 10.4 | 9.8 | 23.4 | 9.2 | **20.6** | 491.5 | 575.0 | 2,232.8 | Magpie faster on all 8; **loads 2.3x faster**; 1.09 to 1.38x Magpie's disk |
| ClickHouse 26.10, text index with word positions | 9.3 | 13.4 | 17.8 | 13.7 | 8.8 | 10.5 | 35.6 | 10.3 | **40.6** | 867.7 | 831.7 | ran out of memory | Magpie faster on all 8; **loads 1.1x faster**; 1.6 to 1.9x Magpie's disk; its load ran out of its 6 GiB on `heavy` |
| Quickwit 0.9.3 | 3.4 | 19.9 | 2.9 | 5.3 | 19.1 | 9.0 | 196 | 3.7 | **33.9** | 472.5 | **491.5** | 1,958.2 | Magpie faster on all 8; **loads 1.4x faster**; disk 1.05x Magpie's on `small`, 1.21x on `heavy`, **0.94x on `real-wildchat`: we lose there** |
| GreptimeDB 1.3.1 | 44.5 | 136 | 72.3 | 15.9 | 12.0 | 11.3 | 139 | 37.9 | **36.0** | - | - | - | Magpie faster on all 8; **loads 1.3x faster**; L not known (all its files: 1,517.1 MB on `small`) |
| Postgres 18.7, GIN | 5.7 | 17.6 | 420 | **0.34** | **0.46** | 80.0 | 276 | 10.9 | 80.4 | 1,501.5 | cannot load | 4,394.5 | **faster on Q4 and Q5**; Magpie faster on 6, loads 1.7x faster, 2.7 to 3.3x less disk; refuses `real-wildchat` (U+0000) |
| ParadeDB 0.27.1 | 2.0 | 7.6 | 2.8 | **0.51** | 6.1 | 19.7 | 308 | 4.7 | **36.5** | 1,503.6~ | cannot load | 4,843.6~ | **faster on Q4; loads 1.3x faster**; Magpie faster on 7; about 3.0 to 3.3x Magpie's disk; refuses `real-wildchat` |
| Elasticsearch 9.5.7 | 9.1 | 15.5 | 7.0 | 5.7 | 8.8 | 14.3 | 238 | 5.8 | 141.7 | 898.0~ | 798.4~ | 4,882.4~ | Magpie faster on all 8, loads 3.1x faster, about 1.5 to 3.0x less disk |
| OpenObserve 1.2.0 | 129 | 562 | 240 | 173 | 185 | 136 | 1,784 | 244 | 72.6 | 495.6~ | 398.8~ | 1,589.4~ | Magpie faster on all 8, loads 1.6x faster; its L is an estimate: under Magpie's on `heavy` and `real-wildchat`; at A (measured) **0.90x Magpie's on `real-wildchat`: we lose there** |
| Apache Doris 4.1.5 | 34.8 | 22.9 | 23.0 | 11.3 | 16.1 | 28.1 | 91.3 | 19.4 | 28.7 | 472.9~ | 452.2~ | load failed | **not counted**: its image does not stop cleanly; every answer right on `small` |

Bold: a number better than Magpie's default (an estimate `~` is never bold). Sources: `results/fair/m7gd.4xlarge-2026-12-05/` (Doris: `results/fair-doris/...`), `node bench/fair-summary.mjs results m7gd.4xlarge-2026-12-05`; the pieces-on row: `results/fair/m7gd.4xlarge-2026-12-05/pieces-on/`.

**In short.** Magpie has the smallest exact store with a text index on `small` and `heavy`, not on `real-wildchat` (Quickwit 491.5 MB against 523.5). Its bulk load is 3.5 to 4.6x slower than the fastest. It has the fastest median on Q2, Q6 and Q8 on every data set and Q7 on `small` and `heavy`; it loses Q1 and Q3 by 0.0025 to 0.023 ms, Q4 (one whole trace) to Tantivy and Q5 to SQLite. A store with no text index can be smaller (DuckDB as a plain table on `small` and `heavy`, ClickHouse with Mastra's table on `real-wildchat`), but takes 0.57 to 89 seconds to find a word.

**What users say in public** (`docs/market/10-rivals-public-voice.md`, a sample of threads, not a market count). The pains that repeat: running the stack yourself (8 sources), search that is slow or cannot be scoped (6), storage overhead and cost (6). Strengths not to attack: ClickHouse's cost for logs and its SQL, the search and the screens of Elasticsearch with Kibana, the ease of the embedded tools. Three things for our own words: (1) Langfuse now has full-text search with a scope, so "they cannot search prompts" would be a stale claim; (2) nobody has published a measured saving from keeping repeated chat history once, and no measured GB per day for LLM traces was found, so our numbers on full-history data (F47, F54) must be shown as measured on named data sets and no wider; (3) direct requests for an embedded trace database are few (2 threads); "easier to host" is the wider need.

**What these numbers do not show.**
- Magpie and five rivals run inside the test process; the servers' times include their network protocol.
- One machine (Linux on Graviton3, local NVMe), one session, one query at a time. No query ran from S3.
- Magpie loaded with 1 indexing thread (its default), Tantivy with 8, DuckDB with one per core. Whether more threads close the load gap is not measured.
- Each rival ran the best settings its own docs give, but its own experts did not tune it. A variant that is not the fair default can be faster: Tantivy merged to one segment after its load is faster than Magpie on Q2 (`results/TABLES.md`, "Other variants").
- `small` and `heavy` are made-up English text; `real-wildchat` is real chats. Agent traces that repeat the whole history in each call were not in the race.
- The phrase test against ClickHouse is fair now: its text index keeps word positions (`textindex-pos`, `hasPhrase`; the option is EXPERIMENTAL in its docs).
- Not run: the stores made for agent traces (below), several queries at once, a kill during writes for the rivals.
- The old laptop table (before 2026-12-06) is in `results/TABLES-old-laptop.md`: not a comparison (rivals with settings their docs do not recommend; one disk number that meant different things per engine). What changed: F105.

### What they have and Magpie does not

| | ClickHouse | Quickwit | ParadeDB | Elasticsearch | DuckDB, SQLite, chDB | Magpie |
|---|---|---|---|---|---|---|
| SQL | yes | not found | yes | not checked | yes | **no** (JSON queries) |
| Many servers that work together | yes | yes | paid version | yes | no | **no** (one writer) |
| Copies of the data on other machines | yes | not found | paid version | yes | no | **no** |
| A paid cloud service | yes | not found (Datadog owns it since 2025) | yes | yes | not checked | **no** |
| Years in production | many | some | few | many | many | **none** |
| Runs inside the app | chDB | no | no | no | yes | yes |
| Data on S3 | not checked | yes | no | not checked | not checked | **a mode of the server, tested on MinIO** (F44), with the faults of a real service made by a test proxy (F88), **and once on Amazon S3 from one EC2 machine** (F94, F95) |

Sources for this table: the reports of parts 2 and 3. A cell is what the public docs say, not a test. "Not found": the pages read do not show it. "Not checked": the reports do not cover it.

### Stores made for agent traces (none was run by us)

Six small open stores for agent traces were found. Five of them are less than a year old.

| Store | What it is | Status | Phrase search | Question over two steps of one trace | SQL | Delete a trace | S3 | Login |
|---|---|---|---|---|---|---|---|---|
| [NightsWatchDB](https://github.com/eKuG/NightsWatchDB) | Rust server, Parquet and its own index | early (made 2026-11-25); its docs say not ready for production | yes | not found | no | no | planned | no |
| [IMBH](https://github.com/moriyoshi/imbh) | Rust library inside the app; Tantivy and DataFusion; traces, logs, metrics | released | no (words only) | no in its typed search | yes | by age only | not found | not found |
| [Zenith](https://github.com/Polarityinc/zenith) | Rust server; Tantivy, Arrow, object storage | alpha; 141 stars | yes | not found | yes | not found | yes, by design | yes |
| [WispTraceDB](https://github.com/GuhaneshT/WispTraceDB) | Go library inside the app | early | not found | not found | no | yes | not found | the app's job |
| [Farfield](https://github.com/Farfield-Dev/farfield) | Go server; object storage first | alpha | yes | not found | not found | not found | yes | no |
| [Pitot](https://github.com/labstack/pitot) | Go server; Parquet and DuckDB; all of observability | alpha; 164 stars | not found | not tested | yes | not found | not found | yes |
| **Magpie** | Rust library inside the app, or a server; Tantivy | private, not released | yes | yes | no | yes | prototype | yes |

"Not found" means that the pages and the code that were read do not show it; it is not proof that it is missing. Stars and dates: GitHub, 2026-11-30. None of these stores was run, so nothing here says which one is faster or safer.

- **Two ideas of theirs to test in Magpie.** NightsWatchDB stores a repeated piece of text once (agent traces repeat the system prompt in every call): that goes at our disk loss. IMBH and Zenith have SQL.
- **The closed stores** (LangSmith's SmithDB, Braintrust's Brainstore, Pydantic Logfire's store) keep data on object storage and run on many servers. No customer can run them alone. Their numbers are their own, on their own data: SmithDB 400 ms median for text search ([post](https://www.langchain.com/blog/introducing-smithdb)), Brainstore 240 ms ([post](https://www.braintrust.dev/blog/brainstore)). Their posts say why a general database was not enough for traces (very large nested payloads; many small requests to object storage): the market's own words for why a trace store is needed.
- **Raindrop's Cistern** (announced in a public post on 2026-12-03 as Raindrop's in-house trace store; no public docs found that day): another closed store of an AI monitoring product. Raindrop's query language RQL ([docs](https://www.raindrop.ai/docs/mcp/rql/)) is SQL-like over events, traces, users and conversations, with at most 24 hours of data per query; its `swarm()` runs a model over thousands of conversations (an app feature that needs fast reads of many whole traces).
- **Not a store:** Quail is an engine that runs AI functions in SQL over tables that live elsewhere. TracePress is an analysis layer.
- **Not everyone uses ClickHouse.** Langfuse and Opik document ClickHouse (ClickHouse bought Langfuse in 2026-01); Phoenix documents SQLite and Postgres; Laminar adds Quickwit for text search; LangSmith and Braintrust built their own stores.
- **Grafana Tempo** asks about the shape of a trace (parent, child), but its documented search of a text attribute scans the blocks, with no word index, and its distributor cuts an attribute at 2,048 bytes by default ([configuration](https://grafana.com/docs/tempo/latest/configuration/)).

### What their users complain about

Selected public reports (issue lists, forums; 10 each for ClickHouse, Elasticsearch, Quickwit and ParadeDB, 3 to 6 for the others). Many are from the projects' own people: a guide, not a count of customers. The themes that repeat: slow trace queries and the machines needed to run the store; search that does not act as expected; memory; upgrades and recovery; for the S3 engines, slow or missing object storage, old files and caches.

### What this changes for us

1. **Disk: now a win on two of three data sets, a loss on real chats** (F105, 2026-12-05, one AWS machine): Magpie has the smallest exact store with a text index on `small` (451.7 MB, Quickwit 472.5) and `heavy` (1,623.7 MB, Quickwit 1,958.2; 1,012.3 with pieces on), not on `real-wildchat` (523.5 MB, Quickwit 491.5; OpenObserve's measured allocated bytes 470.3 too). The `real-wildchat` loss has a plan to win: F82's steps T, I and S (`docs/LAUNCH.md` item 15a). **Before** (the laptop, F2 to F14), disk was our measured loss against ClickHouse, Quickwit and OpenObserve (0.72 against 0.33 to 0.41, a number that meant different things per engine). How we got there. A first fact: Quickwit, on the same library, packs the stored text with zstd level 8 in blocks of 1,000,000 bytes ([source](https://github.com/quickwit-oss/quickwit/blob/bf5cf464224cb118ca6fbb7d9bbc700f3b3f3ceb/quickwit/quickwit-config/src/index_config/mod.rs#L229-L234)); Magpie used level 3 in blocks of 16,384 bytes. Since F50 Magpie's default is level 9 in blocks of 1 MB (D74): 9 to 42% less disk at the same write speed; a read of a whole trace then costs 0.3 to 0.5 ms and a page of 50 search results with previews 2.9 to 6.2 ms. Measured before that (F46): with those two settings Magpie is at 0.419 on `heavy` (Quickwit 0.413) and at 0.333 on real coding-agent traces (0.437 today), but a list with previews gets 17 to 25 times slower, so the default waited for previews from the summary rows (built: D71, F49; a list of traces now reads no stored span). Under OpenObserve's 0.33 needs "store and index a repeated piece once" (ANU-72): an estimate of 0.21 on `heavy` and 0.04 on agent traces with the full history. On real agent traces as recorded, with the whole message list in each model call (F47), Magpie needs 0.495 today and 0.270 with the strong packing; 96% of that text is a repeat, and the places of the words are then 79% of the store. Measured on a throw-away index (F48, not built in the store): with "store and index a repeated piece once" the same real agent traces need 0.036 (0.027 with the strong packing) and `heavy` 0.215 (0.176); a word search then does 8 to 163 times more counted steps. Timed (F51, after the search was made cheaper): where each call holds the whole history a phrase search takes 0.15 to 0.93 of today's time, but a search for a common word or for two words is 2.4 to 34 times slower on every data set and its count 30 to 263 times, so this shape does not go into the store (D75). The shape that came out of the next three bench steps (F52, F54, D78; not built in the store): a new piece stays in its span, a repeat is a pointer, and a span lists the words of its pointers. On throw-away indexes: `heavy` 0.243 (under OpenObserve's 0.33 of our older run), real agent traces with the whole history 0.041 (today 0.268), the data sets with few repeats 1.4 to 4.1 points under today; a word search at today's time; phrases 1.5 to 10 times slower where text does not repeat, which is open. Techniques and sources: `docs/market/6-disk-space.md`.
2. **Run again before any claim** (ANU-70): done on 2026-12-05 for ClickHouse with word positions, chDB, SQLite with tuned indexes, DuckDB 2.0.1 and every other engine of the first table, on current Magpie code (F105). Still open: NightsWatchDB, IMBH, Zenith (and WispTraceDB, Farfield, Pitot) on our data with checked answers, several queries at once.
3. **"Runs inside your app" and "data on S3" are not ours alone** (chDB, DuckDB, SQLite, LanceDB, IMBH, WispTraceDB). What no store in these tables shows together: phrase search with an index, questions over the steps of one trace, sums, deletes for privacy, and one small program.
4. **S3**: tested on MinIO and once on Amazon S3 from one EC2 machine (F94, F95); say no more than that. Our plan matches what the others do (a wait before old files are deleted: 30 minutes in our design, 32 minutes in Quickwit, 1 hour in Tempo, 2 hours in Loki). Our gap: the write log is on the writer's disk, so the writes since the last upload are lost with that disk; Tempo and GreptimeDB can keep the log in Kafka.
5. **The field is filling.** Six small stores for agent traces, five of them from 2026.

### Ideas for our own page (from theirs)

- One short promise and one way to start at the top (SQLite, DuckDB).
- A small install and one real trace question with its answer (chDB, Quail). We have it in `docs/guide/quick-start.md`.
- One picture: "6 parts to run" against "1 program".
- Numbers next to their data, machine and limits, each with a link to its result file (the SmithDB and Brainstore posts show numbers; we add the proof).
- A plain table of what is built and what is not: SQL, copies, S3 (IMBH names its limits on its first page).

## 6. Limits

- Public docs on one day; products change. A cell rests on one read of one page unless the report says it was checked twice. "Not found" means the pages read do not show it.
- No product was run for this research. The only comparison with our own runs is the first table of section 5 (F105: one AWS machine, the limits are next to it); nothing else here says that Magpie is faster or better than a product.
- The complaints are what users wrote in public places that could be read. Reddit is missing. Closed products (Datadog, Braintrust) have almost no public complaints, which says nothing about their quality.
- The "Magpie today" cells are read from the code and the findings; "yes" for speed means synthetic text on one laptop (FINDINGS).
