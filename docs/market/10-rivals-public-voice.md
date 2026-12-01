# What users say in public about rival databases

## Summary

- Read on **2026-12-01**. Counts below are separate public threads/articles in this sample, not market prevalence; sources overlap between themes.
- **Operating the stack: 8 sources**, 2022-09 to 2026-11. Users describe setup, ingestion, scaling, hosting constraints and resource work. [S01], [S02], [S09], [S10], [S11], [S16], [S25], [S28]
- **Slow or poorly scoped search: 6 sources**, 2022-09 to 2026-05. Broad log searches, dashboards and input-versus-output filtering matter. Some complaints now have fixes. [S01], [S04], [S05], [S06], [S09], [S10]
- **Storage overhead and cost: 6 sources**, 2022-09 to 2026-08. Internal logs, repeated payloads, duplicate storage and replicas all appear. [S02], [S09], [S10], [S22], [S23], [S29]
- **Missing search/deletion/retention/payload controls: 5 sources**, 2024-07 to 2026-05. These are distinct requests, not five reports of one defect. [S06], [S07], [S08], [S21], [S29]
- **Memory pressure: 3 sources**, 2022-09 to 2026-08. One is a historical regression with a shipped fix; another is a single small deployment. [S02], [S03], [S09]
- **Do not attack these strengths:** ClickHouse's log economics and SQL; Elasticsearch/Kibana's indexed search and investigation UI; existing embedded tools' convenience. [S09], [S10], [S04], [S11], [S18], [S19], [S20]
- My reading: prove a small operational footprint, useful prompt search and clear retention on a complete workload. A generic “cheaper and faster” claim would misrepresent this evidence.
- Embedded demand exists, but direct requests for an embedded **trace database** remain sparse. Easier self-hosting is a broader, better-supported need. [S13], [S18], [S19], [S25]
- Not found: independently checked LLM storage bills, measured savings from deduplicating repeated chat history, or a broad independent user base for the new small stores.
- No products or benchmarks were run. No sign-in, contact, posting or private source was used. X and indexed chat searches yielded no usable new evidence; this is mainly GitHub, HN and Reddit.

## Scope, counting and the earlier research

This adds public experience to [MARKET section 5](../MARKET.md#5-the-databases-we-compete-with) and the earlier reports on [agent trace stores](5-databases-1-agent-trace-stores.md), [general databases](5-databases-2-general.md) and [search on S3](5-databases-3-search-on-s3.md). It does not repeat their feature matrices or vendor benchmarks. The source ledger supplies the post/comment dates and read date for every source label used below. **OLD** means before 2024-12-01, more than two years before this reading. Older sources establish history, not present defects.

For each finding, the count is the set of sources listed beside it. One thread counts once, even with several speakers, replies, cross-links or an associated fix. Vendor authors, bots and product pitches are excluded from user counts. A user commenting under a vendor's announcement can count; the announcement itself does not. Company engineering accounts describing their own deployments count as users of the database. Anonymous handles are not independently authenticated customers. Counts show the material found, not complaint rates or unique companies. The ranking combines logs, traces and adjacent application data; each example identifies its workload.

**Agreement:** the new user evidence supports the earlier reports' concerns about operating a multi-service stack, broad text queries, and dependable retention. **Qualification:** it also contains strong praise for those same systems. **Corrections to avoid stale launch claims:** Langfuse added scoped full-text search, Tempo added partial oversized-trace responses, and Grafana Cloud Logs added full-text indexing. These changes do not prove every old deployment or query is fixed. [S01], [S02], [S04], [S06], [S09], [S10], [V01], [V05], [V06]

## 1. Pain: what repeats, and what does not

| Rank / finding | Separate sources and period | What the evidence actually supports | Fix or present limit |
|---|---|---|---|
| 1. Self-hosting and pipeline work | **8**, 2022-09-02–2026-11-16: [S01], [S02], [S09], [S10], [S11], [S16], [S25], [S28] | Configuration, exporters, resources, scaling and ingestion failures consume work; managed extension availability can block adoption. | Configuration guidance exists [V02]. No single fix eliminates operational work. The sample does **not** establish a separate Keeper/ZooKeeper complaint pattern. |
| 2. Search or dashboards do not answer quickly or precisely | **6**, 2022-09-02–2026-05-28: [S01], [S04], [S05], [S06], [S09], [S10] | Logs dominate. Users distinguish finding an arbitrary word from fast label/time filtering. Langfuse users need to distinguish an input instruction from an erroneous output. | Langfuse Cloud rollout [V01]; Cloud Logs indexing [V06]. No follow-up benchmark found for the OpenObserve report. Cloudflare's old ES experience is a migration story, not a current ES result. |
| 2. Storage overhead and cost | **6**, 2022-09-02–2026-08-20: [S02], [S09], [S10], [S22], [S23], [S29] | Disk-full incidents, diagnostic logs, repeated history, duplicate event storage and replicas. Three sources concern LLM deployments; not all measure disk. | Langfuse documents TTL/system-log controls [V02]. The SigNoz report has no posted resolution. A question about duplicate storage is not a measured amplification ratio. |
| 4. Missing controls for investigation or data lifecycle | **5**, 2024-07-12–2026-05-28: [S06], [S07], [S08], [S21], [S29] | Scoped search; deletion by user; retention defaults; partial oversized traces; automatic exclusion of repeated tool runtime/history. | Search, deletion and partial trace responses have shipped [V01], [V03], [V05]. Current docs still say retention is per-project [V09]. Runtime-history filtering has a user workaround; a shipped automatic fix was not found [S29]. |
| 5. Memory surprises | **3**, 2022-09-02–2026-08-20: [S02], [S03], [S09] | A small Langfuse stack's reported baseline; a ClickHouse version regression; analytical queries hitting memory limits. Different causes, not a shared minimum RAM requirement. | Related ClickHouse memory accounting fix shipped in 25.6.4.12 [V04]. Cloudflare used sampled aggregate tables. Do not describe the fixed regression as inherent to deletes. |
| Lower-confidence: managed tracing price | **2**, 2026-02-28–2026-07-30: [S24], [S25] | Two LangSmith users seek cheaper options. Neither supplies an invoice or a storage/compute split. | No claim about current pricing or ClickHouse Cloud pricing follows. Pricing changes/fix not established. |
| Lower-confidence: late/missing data or oversized traces | **2**, 2024-07-12–2026-01-16: [S21], [S28] | Tempo could not show a too-large trace; a Langfuse user reports missed ingestion with Redis/S3 errors. | Tempo improvement [V05]. Langfuse root cause and recovery outcome not established; some replies were collapsed. This is **not evidence that ClickHouse lost committed rows**. |
| Lower-confidence: licence-driven distrust | **1**, 2024-08-29, **OLD**: [S26] | An Elasticsearch-to-OpenSearch user says the licence change burned trust and they would not return. | Elastic subsequently offered AGPL for free source portions [V07]. That changes availability, not necessarily user trust. |

These are sample rankings. New 2026 reports carry more weight than old comparison threads. The search and operations themes have several independent settings; individual product rankings would overstate this small, uneven sample. No new comparable user evidence was found here to rank slow `LIKE`, shard upgrades, per-user privacy deletion, or cloud bills **across every store**.

## 2. Praise: strengths to preserve

| Strength | Evidence, count and time span | What not to claim |
|---|---|---|
| ClickHouse makes large log analytics affordable and familiar | **2 deployment accounts**, Cloudflare 2022-09-02 (**OLD**) and Reddit Engineering 2026-03-09. SQL, compression and operating experience drove adoption. [S09], [S10] | Do not call ClickHouse intrinsically expensive. These deployments are logs, not LLM histories. |
| Elasticsearch/Kibana makes investigation convenient | **2 threads**, 2024-05-25–2025-03-26. Users praise filtering/UI and dashboards that answer quickly. [S11], [S04] | Do not dismiss indexed search as waste. Paying for an index can be the user's chosen tradeoff. |
| Quickwit offers useful search with object storage | **3 threads**, 2024-05-25–2025-02-28. Two scale accounts are **OLD**; a 2025 user also praises its speed but wants simpler prefix/infix matching. [S12], [S11], [S01] | Encouraging anecdotes, not reproducible latency/cost guarantees. Term wildcards are documented now [V10]; the exact requested semantics were not retested. |
| Familiar SQL and fewer moving parts | **3 distinct threads**, GreptimeDB 2025-11-15, DuckDB 2026-06-19, ParadeDB 2026-11-16. The workloads differ: telemetry dashboards, coding-agent session analysis, application search. [S15], [S19], [S16] | Convenience already exists. A new store must explain what extra trace work it removes. |
| Embedded retrieval is useful today | **2 LanceDB threads**, 2026-02-10–2026-07-16, with positive users as well as a negative production account. SQLite also has defenders in a 2024 thread. [S17], [S18], [S20] | Do not say vector stores or SQLite are unusable merely because they are not dedicated trace stores. |

## 3. Agent/LLM disk space and cost

The new **LLM-specific** storage evidence is three threads: one deployment with user-reported measurements, one storage-layout question, and one repeated-history complaint with three reporting handles. That is not enough to establish a typical bill. All numbers below belong to the source's setup. None was reproduced.

| Source and workload | User's number or action | Interpretation and limits |
|---|---|---|
| Langfuse/ClickHouse, 2026-08-20 [S02] | **14 GB on disk**, of which **1.6 GB** was observation data; the poster attributes most of the rest to internal query logs. Reports **7.6 GB RAM** for the stack and **5.6 GB** for ClickHouse before events. | One small deployment. Includes infrastructure overhead, not just prompt storage. No independent measurement or workload-normalized ratio. TTL/log controls are documented [V02]. |
| Langfuse, 2026-08-14 [S23] | User sees events in **both S3 and ClickHouse**, with retention set to **0 days**, meaning indefinite retention in their configuration. | A question about two retained representations, not proof that total physical storage doubles. Only a bot answer was shown; not treated as an independently verified explanation. |
| Langfuse/LangChain tool traces, 2025-11-27–2026-01-23 [S29] | Full conversation/runtime copied into each tool-call input. `ichitaka` removes runtime through a custom decorator; two later users report the same problem. | **1 thread, 3 reporters.** No byte count or bill. This is instrumentation bloat; it does not prove inefficient database compression. Automatic product fix not found. |
| LangSmith evaluations, 2026-02-28 [S24] | Poster describes **$2.50 per 1,000 traces** as too expensive for experiments. | Their stated price, not verified current pricing, paid spend, or database cost. Multi-turn evaluation is their use case. |
| LangGraph experiments, 2026-07-30 [S25] | Price prompted looking beyond LangSmith; Langfuse hosting then felt too demanding. | No dollar figure, payload volume or completed replacement reported. |
| Langfuse ingestion, 2025-12-08–2026-01-16 [S28] | The title claims **400 million tokens a day** missing; logs show S3/Redis processing errors, still reported January 6. | Tokens are not disk bytes. No audited loss count, cause or final recovery was established. Do not turn the title into a data-loss statistic. |

Adjacent **log** evidence helps identify questions to test, but is not an LLM estimate:

| Source | Reported numbers | Boundary |
|---|---|---|
| Cloudflare, 2022-09-02, **OLD** [S09] | About **600 bytes/row in Elasticsearch versus 60 bytes/row in ClickHouse**; **8×** reduction in inserter CPU and memory. Reports retaining all events after migration. | Cloudflare's log shape and infrastructure; not chat-history compression. Its analytical query workaround also used sampled tables. |
| Quickwit user `hijinks`, 2024-05-25, **OLD** [S11] | **380 TB** retained in S3, **20 TB/day** ingest, **five search nodes with 6 GB RAM each**, reported sub-second needle searches. | Self-report. Indexer resources, cache state, query mix, storage basis and S3 request charges not supplied. |
| Reddit Engineering, 2026-03-09 [S10] | Millions of log events per second, terabytes per day and **14-day retention**. Replicated S3 copies and manual scaling remained costs. | Large general logging deployment. Retention duration is stated; a cost-driven retention cut is not established. |

**Not found in the usable independent sample:** a measured LLM GB/day figure; an actual monthly storage invoice; an observed compression ratio for repeated agent messages; a before/after bill for removing repeated chat history; or a verified case quantifying sampling, dropping prompt payloads or shortening retention to save money. Searches used terms including `LLM traces`, `storage`, `GB`, `cost`, `duplicate`, `history`, `sampling` and the tracing product names. A relevant vendor engineering post discusses redundant representations [V08], but does not fill this independent-user gap.

My reading: show payload bytes, index bytes, internal logs, replicas and object-store requests separately. Publish savings on measured full-history data only. This report does not establish that repeated history is the largest customer cost.

## 4. Switching stories, including disappointments

Each row is **one source**, not a count of all teams making that move.

| Move | Date and source | Stated reason / outcome |
|---|---|---|
| Elasticsearch → ClickHouse, Cloudflare logs | 2022-09-02, **OLD** [S09] | Resource and query pressure drove the move. Reports lower storage/ingestion costs; had to address large analytical query memory. Successful with work, not a drop-in equivalent. |
| Unnamed logging SaaS → self-managed ClickHouse, Reddit | 2026-03-09 [S10] | Reliability, ingestion latency and integration needs; existing ClickHouse expertise helped. Built UI/search plumbing and still managed scaling. Do not infer which SaaS vendor it was. |
| Elasticsearch → Loki for dashboard work | 2025-03-26 [S04] | User trying to reproduce Kibana dashboards reports slow historical aggregations. Recording rules were being used; no final successful migration demonstrated. |
| Loki → OpenObserve evaluation/deployment | 2025-11-15 [S05] | User reports **20–30 seconds** for a 1 GB / seven-day search, **8–15 seconds** streaming, versus old Loki below **5 seconds** on 12 GB for an allegedly equivalent query. Configuration and cache equivalence unverified; outcome unresolved. |
| LanceDB → Postgres + pgvector | 2026-02-10 [S17] | `fcanesin` says development went well but production slowed, then reports no such problems after switching. Other users in the same thread report successful LanceDB production use. This is chat/retrieval data, not a trace-store benchmark. |
| kube-prometheus-stack → GreptimeDB-based collection | 2025-11-15 [S15] | `sohooo` describes simplifying metrics/logs collection through OTel and building Grafana dashboards in familiar SQL. Small clusters; not proof of a large distributed trace migration. |
| Elasticsearch → OpenSearch | 2024-08-29, **OLD** [S26] | `shoot_your_eye_out` says they moved and would not return after the licence change. Specific workload and savings not supplied. |
| LangSmith → attempted Langfuse self-hosting | 2026-07-30 [S25] | Cheaper software did not remove operational burden for a toy project. Final destination not found. |

ParadeDB's Cloud SQL discussion is a **blocked evaluation**, not a completed Typesense migration: the user wanted the extension on an existing managed database. Vendor suggestions involved a replica or another hosting arrangement. [S16]

## 5. Requests people do not get, or had to wait for

| Request | Evidence of demand | What happened by the read date |
|---|---|---|
| Search inputs separately from outputs; exclude system instructions; search a nested output field | **1 thread, at least 4 requesting handles**, 2025-08-01–2026-02-02. Requests come from debugging wrong tool replies and counting topics actually raised by users. [S06] | Maintainer links the 2026-05-27 release; a requester thanks them on May 28. Cloud release documents input/output/metadata token search. Arbitrary nested-path and role-specific exclusions were not verified as fully satisfied. [V01] |
| Delete a user's traces through the API | **1 thread, 3 requesting handles**, 2024-07-22–2025-01-09; opening post shows **6 thumbs-up and 1 heart**. This is modest support, not a mass vote. [S07] | Maintainer reports release on 2025-04-06 and links deletion documentation [V03]. Do not keep presenting the old request as wholly unmet. Legal sufficiency was not assessed. |
| Instance/org retention defaults and maximums | **1 requester/thread**, 2025-10-08. Concern is forgotten project settings and control of privacy/storage cost. [S08] | Maintainer offers project-creation API defaults; requester says they already ask administrators to do that. Current docs explicitly say no organization/team retention policy [V09]. |
| Inspect an oversized trace instead of getting an error | **1 requester/thread**, 2024-07-12–15, **OLD**, **1 thumbs-up** on the issue. [S21] | Tempo 2.7 adds partial traces through API v2 [V05]. This is a resolved/improved historical need, not evidence of today's complete inability. |
| Stop recording full runtime/chat history on every tool call | **1 thread, 3 reporting handles**, 2025-11-27–2026-01-23 [S29] | User-built filter works for the original reporter; two others request it. No official automatic fix or release note found. |
| Search unpredictable JSON fields across log sources | **1 evaluation thread**, 2025-04-28–30. `atombender` wants a searchable catch-all schema and cross-table queries. [S14] | Vendor responds about capabilities and experimental query tooling. Independent confirmation of that user's full workflow not found. Do not turn their question into a proven unsupported feature. |
| Run search inside an existing managed Postgres installation | **1 thread**, 2026-11-16. Cloud SQL extension availability blocks a ParadeDB evaluation. [S16] | Vendor proposes alternate deployment arrangements. This does not satisfy “use the database I already have” without extra work; no completed outcome found. |

No high-vote, broadly repeated request for one embedded trace database was found in this new sample. Repeated asks inside one discussion demonstrate real use cases, but not market size. Reactions were read on 2026-12-01 and may change.

## 6. Embedded and “no server” demand

| Evidence type | Count / dates | What users actually want |
|---|---|---|
| Direct library/no-long-running-server question | **1 thread**, 2024-03-18, **OLD** [S13] | `amluto` asks whether Quickwit queries can run as a stateless instance or library against object storage. This is logs, not specifically LLM traces. |
| Direct in-process praise | **1 thread**, 2026-07-15–16 [S18] | `Agreeable_Luck9488` values LanceDB being in-process and avoiding another engine to deploy. Personal application; no trace workload established. |
| Observed agent-session analysis with an embedded engine | **1 thread**, 2026-06-19 [S19] | DuckDB user analyses company coding-agent transcripts from S3 and finds SQL easy for agents to write. This proves a use, not a request for a new ingestion/durability system. |
| Simple hosting demand in an LLM workflow | **1 thread**, 2026-07-30 [S25] | User finds Langfuse hosting too much. A respondent praises a small MLflow setup with SQLite/local files. The respondent's endorsement is not a second independent thread. |
| Avoid a separate search system | **1 thread**, 2026-11-16 [S16] | ParadeDB user praises using Django QuerySets and keeping search with Postgres. This is fewer services, not embedded execution. |

Thus **2 direct library/in-process threads**, plus **3 adjacent adoption/simplicity threads**, span 2024-03–2026-11. There is no basis here for “everyone wants embedded.” My reading: offer both a library and a small server, then demonstrate installation, shutdown/reopen and resource use. Those are proposed proof points, not measured product claims.

## 7. Words users use

Exact short excerpts; dates and speakers belong to the linked source ledger. The phrases are evidence for language, not permission to imply endorsement.

| Exact words | Source/date | Useful meaning |
|---|---|---|
| “I want full-text indices” | `nh2`, 2025-02-27 [S01] | Search arbitrary content without manually predicting every filter. |
| “a monitoring tool that needs its own monitoring” | `Educational_Kale_172`, 2026-08-20 [S02] | The supporting stack becomes another operational job. |
| “managing the hosting is too much for me right now” | `type-hinter`, 2026-07-30 [S25] | Small experiments need a small setup. |
| “in process, no need for a separate engine to deploy and maintain” | `Agreeable_Luck9488`, 2026-07-15 [S18] | Embedded execution removes a concrete task. |
| “All fields need to be searchable” | `atombender`, 2025-04-28 [S14] | Users cannot predict all future log fields. |
| “Its a lot of unnecessary data sent your way.” | `ichitaka`, 2025-12-08 [S29] | Repeated instrumentation payload feels wasteful. |
| “safe default” | `aasimmk`, 2025-10-08 [S08] | Retention should not depend on remembering each project. |
| “without having to pay for long-running beefy servers” | `tylerkovacs`, 2024-05-28, **OLD** [S12] | Retaining history should not force permanently large compute. |

My reading for launch language: “Search prompts and replies,” “Keep the history you need,” and “Run it in your app or as one small server” are concrete directions. They are **proposed copy**, not user quotations or verified promises about this repo. Avoid implying that rivals cannot search prompts, delete data or run economically.

## 8. Trust signals

| Signal | Public evidence and scope | Implication for a new store — my reading |
|---|---|---|
| A benchmark must configure the competing system competently | **1 thread**, 2024-03-16, **OLD**: `rcarmo` criticizes a SQLite comparison that omitted indexes. [S20] | Publish schema, indexes, data, queries, correctness checks and limitations. Do not use a deliberately weak baseline. |
| Real production stories beat a logo wall | **2 threads**, 2026-02–07: LanceDB users report conflicting production results; another asks about backing and long-term community support. [S17], [S18] | Name the workload and environment. A small successful demo does not establish production behavior. |
| Helpful maintainers and honest constraints matter | **2 threads**, 2024-05 and 2025-04: Quickwit user praises responsive help; Greptime evaluator challenges an unclear feature/edition boundary. [S12], [S14] | Clear answers, public fixes and an explicit supported scope build trust. |
| Licence reversals can leave lasting damage | **1 thread**, 2024-08-29, **OLD** [S26] | State the licence and commercial boundary clearly. A later licence improvement [V07] does not erase the reported migration. |
| Correctness issues must be traceable to fixes | **1 outside-user issue**, Pitot 2026-11-18 [S27]; owner-only WispTraceDB issue list [N04] | An issue title is not a crash test or a production incident. Publish reproductions and versioned fixes; distinguish maintainer testing from user reports. |

**Crash safety / bus factor:** independent crash-and-recovery success stories for the six new small stores were **not found**. Their code and owner-written issues may expose useful risks, but were already partly covered in the earlier technical research and are not counted as customers. Funding/community questions in [S18] are a signal of longevity concern; a quantified bus-factor requirement was not found. “Who uses this?” cannot honestly be answered with stars, bot PRs or the author's benchmarks.

## 9. By store: top pains, praise and confidence

These short sections index the findings above. Source counts refer to this report's new evidence, not the earlier technical issue lists. The source ledger carries the dates; fixes are in sections 1 and 5.

### ClickHouse, including tracing products built on it

**Pain:** operating the pipeline, resource surprises, broad searches and storage overhead. **Praise:** economical log analytics and SQL. The strongest contrast is the small Langfuse report versus two successful large log deployments. They answer different size/workload questions. [S01], [S02], [S03], [S09], [S10], [S22], [S23], [S28]

Langfuse is well represented here; SigNoz has one new disk-full incident. New usable database-specific user evidence for **Helicone, Laminar and self-hosted LangSmith** was **not found** in the targeted searches. LangSmith hosted-price posts [S24], [S25] do not establish pain caused by its underlying database. Do not transfer Langfuse configuration problems to every ClickHouse-based product. Repeated tool history is an instrumentation complaint, not proof of a database defect [S29]. Memory, search and retention qualifications: [V01], [V02], [V04], [V09].

### Quickwit

**Praise:** three threads, May 2024 (**OLD**)–February 2025, favor search speed or storage/compute separation. **Pain/demand:** a prefix/infix matching concern and a March 2024 (**OLD**) library question. New independent LLM-specific evidence: **not found**. Current docs include term wildcards [V10]; whether they satisfy the exact prefix/infix expectation is unverified. [S01], [S11], [S12], [S13]

### OpenObserve

**Pain:** one November 2025 user reports worse query latency than their old Loki setup. Resolution not found. **Independent praise specific enough to add here:** not found. This contradicts a universal “switching from Loki is faster” story, not OpenObserve's suitability in every setup. [S05]

### Elasticsearch

**Pain:** operations and historical resource/cost pressure; one licence-driven move away. **Praise:** fast filtered investigation and dashboards. Multiple log threads, 2022–2025, include important counterevidence to an anti-index pitch. The oldest migration and licence accounts are **OLD**. [S01], [S04], [S09], [S11], [S26], [V07]

### OpenSearch

**Praise:** an Elasticsearch migrant chose to stay. **Pain:** HN includes frustration with investigation UX, but not enough to rank current disk, shard or LLM-specific problems separately. One 2024 licence thread (**OLD**) and one 2025 discussion; no new reproducible performance comparison. [S26], [S01]

### ParadeDB

**Praise:** one November 2026 thread praises search through ordinary Django/Postgres workflows. **Pain:** the same thread exposes a managed-Postgres extension deployment obstacle. Not LLM-trace evidence; no completed switch or new independent trace-storage complaint found. It supports the earlier integration appeal while showing that deployment convenience depends on the host. [S16]

### Grafana Tempo

**Pain:** one July 2024 (**OLD**) oversized-trace investigation request. **Fix:** partial responses arrived in 2.7. **New independent praise specific to LLM traces:** not found. Do not reuse the closed issue as a current blanket limitation. [S21], [V05]

### Grafana Loki

**Pain:** two 2025 threads describe broad scans or historical dashboard work. **Praise:** a user in the 2024 LogsQL thread still recommends Loki, and the 2025 OpenObserve comparison favors their old Loki setup. Cloud full-text indexing announced in November 2026 changes the comparison; self-hosted parity and effects on these exact queries were not established. [S01], [S04], [S11], [S05], [V06]

### GreptimeDB

**Praise:** one November 2025 telemetry user values a simpler stack and SQL. **Demand:** one April 2025 evaluator asks about dynamic schemas and feature boundaries. Evaluation questions are not production failures. No new LLM-trace bill, crash or disk complaint found. [S14], [S15]

### DuckDB

**Praise:** a June 2026 user analyses real coding-agent sessions from S3. **Pain:** no new independent trace-specific complaint sufficiently established here; the earlier technical FTS limitations are not counted again. The 2024 SQLite comparison dispute is about benchmark quality, not proof of DuckDB failure. [S19], [S20]

### SQLite

**Praise:** familiarity and low dependency burden; a July 2026 respondent recommends it for small MLflow deployments. **Pain:** a March 2024 (**OLD**) log user finds NFS awkward. This is one storage-environment anecdote, not a current durability defect. A large new trace-storage complaint pattern was not found. [S20], [S25]

### LanceDB

**Pain:** one February 2026 production slowdown/switch account and July questions about long-term backing. **Praise:** positive production replies and explicit in-process appreciation. Two threads, February–July 2026; mostly retrieval/application data. The evidence is mixed, not grounds to dismiss it for AI workloads. [S17], [S18]

### Postgres

**Praise:** one user reports success after leaving LanceDB for Postgres/pgvector; another values keeping search in Postgres with ParadeDB. **New trace-specific pain:** not found beyond the earlier report's already-listed issues. Neither positive story proves whole-trace queries or prompt-history storage economics. Two threads, February–November 2026. [S17], [S16]

### NightsWatchDB

Independent pain/praise: **not found**. Public issue endpoint returned no issues or PRs. Exact-name public searches found no usable outside-user account. No claim that it has no users. [N01]

### IMBH

Independent pain/praise: **not found**. The complete issue/PR listing returned two issues, both owner-authored and already covered by the earlier research. Do not count them as two customers. [N02]

### Zenith

Independent pain/praise: **not found**. The issue/PR listing contained no non-PR issues. Exact repository-name searches avoided unrelated products named Zenith. [N03]

### WispTraceDB

Independent pain/praise: **not found**. Two owner-authored issues dated 2026-10-30 concern WAL group commit and rollup double-counting; both showed open. These are maintainer signals, not outside-user complaints, and no released fix was verified. [N04]

### Farfield

Independent pain/praise: **not found**. The listing contained no non-PR issues. Search results for other tools also named Farfield were excluded; an unrelated product's popularity is not evidence for this store. [N05]

### Pitot

**Pain:** one outside-user report, 2026-11-18, says Google OIDC login fails because an unsupported `groups` scope is always requested. It gives a reproduction and suggested patch for v2026.11.9-alpha; still open, no release fix found. **Independent praise:** not found. Six issue/PR pages were checked; the remaining issues were member-authored. This adds one real outside voice to the earlier maintainer-only evidence, not a broad adoption signal. [S27], [N06]

## 10. Sources, dates and search limits

**Every source below was read on 2026-12-01.** Dates are publication/comment dates, not search-engine crawl ages. HN item timestamps and Reddit public JSON were used where the rendered page only said “months ago.” A date range refers to the comments used, not uninterrupted reporting. All source labels elsewhere inherit this read date and the dates below.

### Independent public voices

| ID | Public source and speaker | Posted / comments used | Scope |
|---|---|---|---|
| S01 | [Telescope discussion][S01], `nh2`, `sleepybrett` | 2025-02-26–28 | Log search and operational experience; author pitches excluded. |
| S02 | [Self-hosted Langfuse disk report][S02], `Educational_Kale_172` | 2026-08-20 | Small LLM deployment; unverified user measurements. |
| S03 | [Langfuse #7764][S03], `Millmer` | 2025-07-09 | Deletion-triggered failure on ClickHouse 25.6.2.5; human maintainer diagnosis used, bot explanation excluded. |
| S04 | [Configuring Loki][S04], `Shogobg` | 2025-03-26 | Kibana dashboard replacement. |
| S05 | [OpenObserve production learning][S05], `Fit-Sky1319` | 2025-11-15 | Query comparison against user's old Loki setup. |
| S06 | [Langfuse scoped search #8257][S06], `jannikmaierhoefer`, `xstraven`, `Sushant20`, `mcalder-yelp` | 2025-08-01–2026-05-28 | Requests through February 2026; release reply May 27 and thanks May 28. |
| S07 | [Delete user's traces #2704][S07], `Stormyy`, `michaelgrewal`, `EBazarov` | 2024-07-22 (**OLD**)–2025-04-06 | Requests July/September 2024 and January 2025; release reply April 2025. |
| S08 | [Retention defaults #9590][S08], `aasimmk` | 2025-10-08–10 | Request and API workaround. |
| S09 | [Cloudflare log analytics migration][S09], company engineering account | 2022-09-02, **OLD** | User of the databases; general logs, adapted from its conference presentation. |
| S10 | [Reddit Engineering logging stack][S10], `DaveCashewsBand` | 2026-03-09 | First-party deployment report; not a database vendor's customer case study. |
| S11 | [LogsQL discussion][S11], `hijinks`, `BillFranklin`, `gbuk2013`, `rixrax` | 2024-05-25–29, **OLD** | One thread despite several products/speakers; vendor comparisons excluded. |
| S12 | [Quickwit production comment][S12], `tylerkovacs` | 2024-05-28, **OLD** | Billions of objects; no reproducible benchmark. |
| S13 | [Vector/log storage discussion][S13], `amluto` | 2024-03-18, **OLD** | Direct library/stateless-query question. |
| S14 | [Greptime/ELK discussion][S14], `atombender` | 2025-04-28–30 | Evaluation requirements, not a failed Greptime deployment. |
| S15 | [Greptime telemetry user][S15], `sohooo` | 2025-11-15 | Metrics and logs; vendor reply excluded from praise count. |
| S16 | [ParadeDB discussion][S16], `anon373839`, `nehalem` | Thread 2026-11-13; cited user comments 2026-11-16 | Application search and managed database fit. |
| S17 | [LanceDB production discussion][S17], `fcanesin`, `nickpadge` | Thread 2026-02-08; cited comments 2026-02-10 | Negative and positive production experience in one thread. |
| S18 | [LanceDB feedback][S18], `Agreeable_Luck9488`, `liprais` | 2026-07-15–16 | Embedded app and longevity questions; self-identified employee reply excluded. |
| S19 | [DuckDB coding-agent analysis comment][S19], `0xferruccio` | 2026-06-19 | Real agent-session analysis, not a trace ingestion benchmark. |
| S20 | [SQLite versus DuckDB discussion][S20], `rcarmo`, `fock`, other users | 2024-03-16–19, **OLD** | Log use, familiarity and benchmark skepticism. |
| S21 | [Tempo #3862][S21], `atavakoliyext` | 2024-07-12–15; maintainer follow-up 2024-09-29, **OLD** | Closed by stale automation; subsequent feature release checked separately. |
| S22 | [SigNoz #10994][S22], `rohanguptaapplore` | 2026-04-17 | Disk full, reinstall, trace/log UI errors; no posted answer. |
| S23 | [Langfuse duplicate-storage question #16140][S23], `tushar-toddle` | 2026-08-14 | User observation/question; bot answer not evidence of cause. |
| S24 | [LangSmith evaluation price concern][S24], `ITSamurai` | 2026-02-28 | Stated unit price; no paid invoice. |
| S25 | [Looking beyond LangSmith][S25], `type-hinter`, `Hoover_cz` | 2026-07-30 | Cost/hosting tradeoff and MLflow recommendation. |
| S26 | [Elasticsearch licence discussion][S26], `shoot_your_eye_out` | 2024-08-29, **OLD** | Reported OpenSearch migration; workload unspecified. |
| S27 | [Pitot #503][S27], `tdarenkov` | 2026-11-18 | Outside-user issue; GitHub association `NONE`; zero reactions at reading. |
| S28 | [Langfuse ingestion #10968][S28], `takefy-dev` | 2025-12-08–2026-01-16 | S3/Redis errors; ClickHouse Cloud used; no confirmed database data-loss cause. Some intermediate replies were collapsed. |
| S29 | [Repeated tool runtime/history #10752][S29], `ichitaka`, `bourne-AJ`, `dahnny012` | 2025-11-27–2026-01-23 | User filtering workaround; three reporters, one thread. No measured disk savings. |

### Vendor material used only to check fixes or qualify old complaints

| ID | Source | Publication / status date | What it establishes |
|---|---|---|---|
| V01 | [Langfuse full-text search launch][V01] | 2026-05-27 | Cloud/v4-preview rollout; separate input/output and string metadata API operators. Vendor timing claims not counted as user measurements. |
| V02 | [ClickHouse for self-hosted Langfuse][V02] | Undated live guide; read 2026-12-01 | Retention and system-log configuration mitigation; not proof every affected user applied it. |
| V03 | [Langfuse data deletion][V03] | Live docs; release dated 2025-04-06 in [S07] | API capability; precise historical release note not found. |
| V04 | [ClickHouse 25.6.4.12 changelog][V04] and [related regression #82627](https://github.com/ClickHouse/ClickHouse/issues/82627) | [Release published 2025-07-15](https://github.com/ClickHouse/ClickHouse/releases/tag/v25.6.4.12-stable); regression discussion June–July 2025 | Backport #83674 / fix #83607 for incorrect memory accounting. No direct retest of [S03] found. |
| V05 | [Tempo 2.7 release notes][V05] | [Release published 2025-01-13](https://github.com/grafana/tempo/releases/tag/v2.7.0) | API v2 returns partial traces above the byte limit, PR #3941. |
| V06 | [Grafana Cloud Logs full-text search GA][V06] | 2026-11-17 | Cloud feature has shipped. OSS self-hosted equivalence and these users' outcomes not verified. |
| V07 | [Elastic open-source announcement][V07] | 2024-08-29, **OLD** | Addition of AGPL option for free source portions; not a claim that every distribution/feature has identical terms. |
| V08 | [Simplifying Langfuse for Scale][V08] | 2026-03-10 | Vendor describes redundant representations and read-time deduplication work. Not independent evidence of users' repeated-chat storage bills. |
| V09 | [Langfuse retention docs][V09] | Undated live docs; read 2026-12-01 | Explicitly per-project; organization API does not mean an organization-wide policy. |
| V10 | [Quickwit query language][V10] | Undated live docs; read 2026-12-01 | Term wildcard/prefix support; not verification of exact substring behavior or a dated fix for [S01]. |

### Small-store audit and negative search results

These are **2026-12-01 snapshots**, not dated user posts. Issue lists were fetched anonymously with `state=all&per_page=100`; PRs and bots were excluded from issue counts. All returned items were examined for author association. The short lists fit on one page; Pitot required six pages, the last containing 22 items. This bounds the audit; it is not a claim about every discussion or unindexed user.

| ID | Public listing | Result |
|---|---|---|
| N01 | [NightsWatchDB issues/API][N01] | 0 returned items; independent account not found in exact-name web/HN/Reddit/X searches. |
| N02 | [IMBH issues/API][N02] | 66 issues/PRs, 2 non-PR issues, both owner-authored; independent account not found. |
| N03 | [Zenith issues/API][N03] | 35 issues/PRs, 0 non-PR issues; independent account not found using repository identity to disambiguate. |
| N04 | [WispTraceDB issues/API][N04] | 2 issues, both owner-authored, 2026-10-30; no independent account found. |
| N05 | [Farfield issues/API][N05] | 30 issues/PRs, 0 non-PR issues; unrelated same-name products excluded. |
| N06 | [Pitot issues/API, page 1][N06] | Pages 1–6 checked; one outside-author issue [S27], remaining non-PR issues member-authored. No independent deployment praise found. |

**Search coverage and limits:** searches combined each database name with logs/traces/LLM, storage, memory, slow search, migration, self-hosting and embedded/library terms. Exact GitHub repository identities disambiguated small stores. HN, Reddit and public GitHub supplied the usable material. Public X searches, indexed Slack/Discord archive searches and Stack Overflow searches did not add a suitable dated independent report. Public review sites were not systematically audited. No private community was entered; no sign-in-only content was used. Reddit's direct fetch sometimes returned a block page; readable public web-rendered pages/JSON supplied the cited content. “Not found” means not found in this pass, not that nobody has the problem. Full deleted comments, hidden replies, support tickets, current customer bills and production outcomes remain unchecked.

[S01]: https://news.ycombinator.com/item?id=43181862
[S02]: https://www.reddit.com/r/buildinpublic/comments/1vteeua/our_selfhosted_langfuse_stack_stored_14gb_on_disk/
[S03]: https://github.com/langfuse/langfuse/issues/7764
[S04]: https://www.reddit.com/r/grafana/comments/1jk0xjy/how_to_configure_loki_correctly/
[S05]: https://www.reddit.com/r/Observability/comments/1oxliot/open_observe_prod_learning/
[S06]: https://github.com/orgs/langfuse/discussions/8257
[S07]: https://github.com/orgs/langfuse/discussions/2704
[S08]: https://github.com/orgs/langfuse/discussions/9590
[S09]: https://blog.cloudflare.com/log-analytics-using-clickhouse/
[S10]: https://www.reddit.com/r/RedditEng/comments/1rpbk7u/olap_is_all_you_need_how_we_built_reddits_logging/
[S11]: https://news.ycombinator.com/item?id=40449299
[S12]: https://news.ycombinator.com/item?id=40496048
[S13]: https://news.ycombinator.com/item?id=39737122
[S14]: https://news.ycombinator.com/item?id=43825798
[S15]: https://news.ycombinator.com/item?id=45935901
[S16]: https://news.ycombinator.com/item?id=50484998
[S17]: https://news.ycombinator.com/item?id=46933779
[S18]: https://www.reddit.com/r/dataengineering/comments/1uxh399/any_feedback_on_lancedb/
[S19]: https://news.ycombinator.com/item?id=48595128
[S20]: https://news.ycombinator.com/item?id=39724235
[S21]: https://github.com/grafana/tempo/issues/3862
[S22]: https://github.com/SigNoz/signoz/discussions/10994
[S23]: https://github.com/orgs/langfuse/discussions/16140
[S24]: https://www.reddit.com/r/LangChain/comments/1rgxukj/using_langsmith_for_experiments_and_evaluation/
[S25]: https://www.reddit.com/r/LangChain/comments/1varga1/anyone_here_using_lang_graph_with_o11y_that_is/
[S26]: https://www.reddit.com/r/programming/comments/1f4ealr/elasticsearch_is_open_source_again/
[S27]: https://github.com/labstack/pitot/issues/503
[S28]: https://github.com/orgs/langfuse/discussions/10968
[S29]: https://github.com/orgs/langfuse/discussions/10752
[V01]: https://langfuse.com/changelog/2026-05-27-clickhouse-full-text-search-fast-mode
[V02]: https://langfuse.com/resources/engineering/clickhouse-for-self-hosted-langfuse
[V03]: https://langfuse.com/docs/data-deletion
[V04]: https://github.com/ClickHouse/ClickHouse/blob/master/docs/changelogs/v25.6.4.12-stable.md
[V05]: https://grafana.com/docs/tempo/latest/release-notes/version-2/v2-7/
[V06]: https://grafana.com/blog/find-the-log-line-that-matters-faster-with-full-text-search-in-grafana-cloud-logs/
[V07]: https://www.elastic.co/blog/elasticsearch-is-open-source-again
[V08]: https://langfuse.com/blog/2026-03-10-simplify-langfuse-for-scale
[V09]: https://langfuse.com/docs/administration/data-retention
[V10]: https://quickwit.io/docs/reference/query-language
[N01]: https://api.github.com/repos/eKuG/NightsWatchDB/issues?state=all&per_page=100
[N02]: https://api.github.com/repos/moriyoshi/imbh/issues?state=all&per_page=100
[N03]: https://api.github.com/repos/Polarityinc/zenith/issues?state=all&per_page=100
[N04]: https://api.github.com/repos/GuhaneshT/WispTraceDB/issues?state=all&per_page=100
[N05]: https://api.github.com/repos/Farfield-Dev/farfield/issues?state=all&per_page=100
[N06]: https://api.github.com/repos/labstack/pitot/issues?state=all&per_page=100&page=1
