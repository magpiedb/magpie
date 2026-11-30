# Market: what AI observability and evals need, and what Magpie must do

**Status: SECOND-HAND for every fact about other products** (their public docs, repos and issue lists, read on 2026-11-29; no product was run). **Checked in our code for every "Magpie today" cell** (2026-11-29). Ticket ANU-55. This file is kept up to date: change it when a feature ships or a product changes.

The four research reports with every link are in `docs/market/`:

| report | what is in it |
|---|---|
| `1-ingest-view-numbers.md` | getting data in, looking at data, numbers: 31 features x 10 products |
| `2-evals.md` | scores, datasets, experiments, judges, human review: 36 features x 15 products, and the data model of each |
| `3-prompts-rules-selfhost.md` | prompt tools, rules that companies need, self-hosting, prices and limits |
| `4-usage-and-complaints.md` | how much each product is used; 97 public complaints in 8 themes |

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
| Self-hosting is heavy | 23 | Langfuse needs 6 parts and has "no plans to create a lightweight mode"; upgrades with long data moves | one process, small memory, a stable file format | yes for one process (7 MB per open store, F25). Upgrade path between schema versions: no (a new schema refuses an old store) |
| Slow search, filters, dashboards | 21 | a 35 s timeout at 63 M rows; advice ">=128gb memory"; text search wrong for Thai | fast lists and sums at that size; search right in every language | yes for speed on synthetic text (100 M spans: the newest 50 spans with a word 1.9 ms, a phrase count 0.6 ms, page 1 of the trace list 1.3 ms, F29). Chinese and Japanese: yes. Thai, Lao, Khmer, Burmese, Korean: yes, by pairs of characters; 16 languages have a test sentence (F30). A word typed with no space is found as one thing, in every script (F32). Word forms, text without accents: no |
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
| Trace tree and timeline | 10 | all spans of a trace by id, small fields only; the full text of one span in a second call | partly: `get_trace` returns full spans only | ANU-57 |
| Word search over inputs and outputs | 5 yes, 3 substring only | words and phrases, newest first, in a time range, with other filters | yes | |
| Substring search | 4 | a second search mode | yes (D48, F38): `contains` and `prefix`, read from the word list of each segment, no extra index; not byte-exact; a limit of 16,384 matching words for a text of several pieces. Times not measured | ANU-42 |
| Search in metadata and errors | 3 of 11 (F22) | index those texts too | partly (D52, F39): `errorText` searches error messages (words, phrase, contains, prefix). Attribute values: exact match only | |
| No cut of the indexed text | LangSmith keeps 2,000 tokens per field, Datadog 20,500 characters | index all text, with a test | yes (F15, F16) | |
| Filters by metadata, tag, user, session, time, errors, score | 10 | fast, with cursor pages; "root span has X" and "any span has X" | yes; the root span: `root` (D38) | |
| Filters by cost, latency, tokens of a trace; OR and NOT | 10 have filters; 3 have SQL; 2 have no OR | filters on trace totals; AND, OR, NOT as typed JSON | yes (D38, F31): `and`, `or`, `not` on span and trace filters; ranges of span count, error count, tokens, cost, duration. Speed of the new shapes: not measured | ANU-44 |
| Sessions | 8 yes, 2 partly | one row per session with totals and previews; its traces in time order | yes (D31) | |
| Users view | 3 | top users by cost in a time range; the traces of one user | yes (0.6 s at 100 M spans, slow: ANU-53) | ANU-53 |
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
| Mask private data before it leaves the app | 8 | a hook in the libraries | no | ANU-46 |
| Mask at ingest | 4 | a place in the server write path that can change text before it is stored and indexed | no | ANU-46 |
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
7. **Large traces**: built and proven (D44, F35, ANU-57): 30,000 and 100,000 spans in one trace, a 30 MB span, a light list of the spans of a trace. Times not measured. 13 complaints.
8. **Every language**: done for search by words, characters and pairs of characters; 16 languages tested (F30, ANU-58). A run of Thai or Chinese typed with no space is found as that run (F32, ANU-62). Open: one Unicode normal form, accents, Arabic and Hebrew marks. Named in the complaints.
9. **Import in time order**: built (D53 to D55, F40, ANU-32): one command, three formats, a memory limit for new data. Open: the memory limit when stored spans are replaced; old data into a live store; times.
10. **Export**: built (D45, F36, ANU-59): all rows of a filter as JSON lines, as a stream. Times not measured. 9 of 10 export.
11. **A time series grouped by a field**, and percentiles of cost and tokens: built (D43, F34, ANU-60); speed not measured. The base of every dashboard.
12. **Real Amazon S3** (ANU-24).

### Should have

- Experiments: run and item ids on traces, two runs joined by item. Dataset items. A feed of new traces for evaluators.
- A masking hook in the libraries and in the server (ANU-46).
- Images and audio kept apart from the text.
- In the server: roles, an audit log, counts of use per tenant, rate limits, export to a bucket on a timer, a project field.
- A stable upgrade path between file format versions.
- Faster sums over fields with many values (ANU-53); fewer threads per store (ANU-51); lists of the newest N that stop early (ANU-56).

### Not ours (the screen and the app on top)

- Every screen: trace tree, timeline, dashboards, playground, saved views, shared links, compare view.
- Prompt management (the store part exists: a prompt name and version as attributes, with a filter).
- Judges, evaluator libraries, guardrails, a model gateway.
- Annotation queues and assignments.
- Sending alerts; single sign-on; compliance papers; hosted plans.

## 5. Limits

- Public docs on one day; products change. A cell rests on one read of one page unless the report says it was checked twice. "Not found" means the pages read do not show it.
- No product was run. Nothing here says that Magpie is faster or better than a product: that needs our own runs on the same data (ANU-54).
- The complaints are what users wrote in public places that could be read. Reddit is missing. Closed products (Datadog, Braintrust) have almost no public complaints, which says nothing about their quality.
- The "Magpie today" cells are read from the code and the findings; "yes" for speed means synthetic text on one laptop (FINDINGS).
