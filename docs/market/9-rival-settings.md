# Rival settings for a fair re-run (ANU-70)

## Summary

1. **Correctness comes first.** The rival harnesses cover Q1–Q8, not Q12–Q23. Missing implementations are not evidence that an engine lacks a feature. [Contract](../../bench/SPEC.md).
2. **LanceDB Q6 is not the same benchmark:** JavaScript sums raw rows. Its text counts also fetch ranked matches. Separate this adapter result from native database aggregates. [Harness](../../bench/lancedb/run.mjs).
3. **The Mastra DuckDB API baseline asks a different Q6:** its window uses span end time. It cannot search prompt/output text through the API used. Keep it outside the engine ranking. [Harness](../../bench/mastra-duckdb/run.mjs).
4. **ClickHouse needs a positional phrase variant and typed metrics.** The harness omits positions and repeatedly extracts JSON for sums. Current docs still call positional text indexes experimental; label that variant accordingly. [CH-text], [CH-types]. Elasticsearch Q7 also uses `bucket_selector` under `composite`, which current docs say is unsupported; resolve that conflict before timing. [ES-composite].
5. **GreptimeDB uses the wrong word function for its index.** `matches_term` scans with the selected Tantivy backend; `matches()` uses that index. [GT-index].
6. **Quickwit leaves its partial-result cache enabled.** Disable it. GreptimeDB and Doris also have intermediate-result caches to address. A whole-query cache switch alone is insufficient. [QW-node], [GT-config], [DO-cache].
7. **Postgres combines input and output in one text vector.** This can create a phrase across the field boundary. Separate the vectors; keep positions. [PG-text].
8. **Disk comparisons mix different boundaries.** Some count live indexes, some include WAL, and Doris excludes FE state. Publish live data and complete recoverable-store size separately. See the engine sections.
9. **ParadeDB omits aggregation/join columns from its search index.** Add columnar fields and verify pushdown. Its existing COPY and VACUUM steps are useful. [PD-columnar], [PD-reads].
10. **Elasticsearch and Tantivy retain avoidable text overhead.** Test documented compression and disable unused norms; preserve positions and complete text retrieval. [ES-disk], [TV-settings].
11. **SQLite and several servers use weaker acknowledgment durability than disk-synced writes.** Separate durability tiers before comparing load times. [SQ-pragma], [OO-config], [GT-config].
12. **Doris and OpenObserve tokenization needs explicit checks.** Preserve stop words, one-character words, and separate fields. Exact phrase equivalence is not established by a substring check. [DO-analyzer], [OO-config].
13. These are ranked research judgments about comparability, not measured speedups. No engine, build, test, or benchmark was run for this report.

## Evidence and scope

**Read date for every local file and public source in this report: 2026-12-01.** Local facts refer to checkout commit `189a126ea2c104a1caf5593c3bc6a055ca3b7ff7`. The source list gives the version scope for each public link. “Rolling docs” means the page describes the current product, but does not establish that every option exists in an older pin. Such options need a version check before implementation. “Not found” means not found in the sources read, not proof of absence.

The numbered answers follow the nine questions in the brief. **All proposed changes and schema choices are my reading of the cited sources.** They are candidates for a checked re-run, not claims of an optimum. Exact gains, compression ratios, sufficient RAM, and the best batch/block sizes for these data are **not measured**.

The local inventory also contains `mastra-duckdb` and `tantivy-deep`; both are covered below. `magpie`, `node`, `python`, `scale`, `import`, `tenants`, `real`, and `pieces-estimate` are our engine/binding or workload tools, not additional rival databases. Sources: [bench tree](../../bench/), [dependencies](../../package.json), [contract](../../bench/SPEC.md).

## One rule for all engines

These are proposed comparison rules, grounded in the [contract](../../bench/SPEC.md) and [repo rules](../../AGENTS.md).

- Same files, row order, field values, query meanings and truth. Record hashes/counts. Preserve full input/output and their boundary; no expiry or truncation.
- Check exact counts, IDs, ties, retrieved text, integer sums and mutations before accepting time. Strengthen Q4 beyond count/length checks. Approximate percentiles do not pass exact ranks. Missing extras stay **not implemented/not tested**.
- Q7 predicates may match different spans. Charge every client join call and label it. Q6 must aggregate inside the engine. Never replace exhaustive counts with top-K.
- Equal total CPU/RAM/storage placement; include client memory. Recreate containers and record effective limits. Run alone on AC power. Native-host and VM results are different comparisons.
- Declare acknowledgment durability: RAM, OS-buffered/WAL, or disk-synced. Final checkpoint durability is separate. One replica does not measure host-loss availability.
- Time conversion, load, index builds, visibility, compaction and final persistence, separately and together. Report peak temporary space. Frozen/fully merged and live stores are separate variants.
- Report **live data** (raw text, columns, every index/view) and **recoverable store** (plus required WAL, catalog, metadata and retained versions). Separate allocated bytes from file lengths. Itemize rebuildable caches/logs; do not double-count index components.
- Disable full/intermediate answer caches. Keep ordinary file/page/index caches for warm runs. Record settings and hits. First run plus seven warm runs; first means “new process, OS cache may be warm.” Fetch responses inside timing.
- Allow maintained summaries/alternate sort orders for every engine; charge builds, updates and bytes. Keep a raw-table variant. Do not precompute answers for the selected needles.

## ClickHouse

Local evidence: [launcher](../../bench/clickhouse/run.sh), [schema, load and queries](../../bench/clickhouse/bench.mjs).

1. **Version.** Pin: `26.10.3.7`. Latest stable listed: `26.11.6.4-stable`; the release list also has later 26.10 fixes. The 26.11 notes include aggregation changes relevant to many groups and spilling. Re-run on one exact stable build, recording `version()`, image digest and effective settings. Do not attribute a version change to schema tuning. [CH-release], [CH-26.11].
2. **Disk.** Store raw text as `String`, not JSON-quoted text. Start with `CODEC(ZSTD(1))`; compare higher documented ZSTD levels separately. Try `Delta, ZSTD` on ordered integer/time columns and `LowCardinality(String)` for kind/model. Sorting affects compression as well as pruning. [CH-compression], [CH-types]. Index knobs: `dictionary_block_size`, `dictionary_block_frontcoding_compression`, `posting_list_block_size`, `posting_list_codec` (`none|bitpacking|pfor`). Granularity is part-wide. Their best values here are not measured. [CH-text]. `OPTIMIZE FINAL` is already timed for both tables. Keep it only for the declared frozen-store variant; docs warn against routine forced final merges. Sum active `system.parts.bytes_on_disk` for all tables/projections, then audit inactive parts, metadata and logs separately. [CH-optimize], [CH-parts].
3. **Words/phrases.** Use separate fields, `support_phrase_search=1`, and MergeTree setting `allow_experimental_text_index_phrase_search=1`; query `hasPhrase`. This format is experimental. Word functions: `hasAnyTokens`/`hasAllTokens`, with explicit lowercasing and no language filters. `splitByNonAlpha` has ASCII boundaries. Check preprocessor compatibility; it differs by function. Without positions, `hasPhrase` rechecks candidates. [CH-text].
4. **Q12.** Test `ngrams(3)` plus exact LIKE. Short needles need a scan. Alternative: `use_text_index_like_evaluation_by_dictionary_scan`, restricted to suitable word/array indexes without preprocessing. Extra-index cost and fastest variant are not measured; availability in the old pin is unverified. [CH-text].
5. **Aggregates/traces.** Promote model, token counts, error presence, duration, and integer cost into typed columns at load. Avoid repeated `JSONExtract` in Q6. Keep trace-local ordering for Q4; test a time/kind/model projection or an explicitly charged summary table for Q5–Q7 and extra totals. A date partition is for lifecycle management, not a replacement for a useful sort key. Low-cardinality dimensions are suitable candidates; IDs are not automatically low-cardinality. [CH-types], [CH-projections]. Q7's `countIf` groups are a reasonable same-trace implementation. Use exact quantile/rank logic, not approximate `quantile`; confirm the discrete convention against Q14/Q21b. [CH-quantile].
6. **Load.** Today's single streamed JSONEachRow insert avoids tiny inserts but also parses the framework JSON layout. Native format is the documented efficient path; JSONEachRow is valid when conversion is charged. Docs recommend batching, commonly 10,000–100,000 rows; for wide text use a byte cap. Async insert acknowledgment must wait for flush (`wait_for_async_insert=1`) and still does not imply per-insert fsync. Keep synchronous batches for the common single-writer case. [CH-insert]. Record `fsync_after_insert` and `fsync_part_directory`; ClickHouse's usual buffered writes are not Postgres's fsync-on durability tier. [CH-durability], [CH-merge-settings].
7. **Caches.** Explicitly set `use_query_cache=0` and `use_query_condition_cache=0`. The latter caches predicate decisions across queries. Keep mark, primary-index, dictionary and filesystem caches in warm runs. Other full-answer cache outside the server/client: not found in this harness. [CH-cache], [CH-condition].
8. **Memory.** Today: 6 GB container, no explicit CPU cap, and potential reuse. Set one measured total budget; keep query memory below it and allow merge/index-build overhead. Configure spilling instead of letting a large GROUP BY hit the container limit. A documented workload-specific minimum for this corpus: not found. The 256 MB insert-block ceiling is not a process memory limit. [CH-memory], local launcher.
9. **Unequal parts.** Positions currently require an experimental setting. ReplacingMergeTree deduplication is not immediate upsert visibility: extra update tests need correct identity/version semantics and query handling, not merely a final load merge. JSON quoting changes indexed text for escapes. Server protocol overhead remains different from an in-process library. [CH-text], [CH-replacing], local harness.

| today in our harness | change to | why | source |
|---|---|---|---|
| Text index without positions; `hasPhrase` | Add a separately labeled positional experimental variant | Give phrase search its documented positional path | [CH-text] |
| JSON attributes parsed during Q6; JSON-quoted text | Typed metrics/dimensions and raw text | Avoid unnecessary parsing and escaped-text semantics | [CH-types], [CH-compression] |
| No explicit compression/index tuning | ZSTD baseline; record posting/dictionary defaults; test one change at a time | Compare space/read tradeoffs without inventing an optimum | [CH-compression], [CH-text] |
| Cache defaults and potentially reused container | Explicit answer-cache off; fresh pinned container | Repeated answers and stale limits invalidate comparison | [CH-cache], [CH-condition], local launcher |
| Only active-part size | Live-part and recoverable-store totals | Account for all retained data and metadata | [CH-parts] |

## chDB (in-process ClickHouse)

Local evidence: no chDB harness or dependency pin in [bench](../../bench/) or [package.json](../../package.json).

1. **Version.** Latest release found: chDB `4.5.1`, requiring `chdb-core>=26.11.1`. Pin both wrapper and core; this is not the same version as the server's 26.10.3.7 pin. [CHDB-release].
2. **Disk.** Use a persistent on-disk MergeTree database, then the ClickHouse codec, index and size rules above. An in-memory query over a Python dataframe or source file is not a durable-store size result. Exact wrapper-specific storage knobs beyond ClickHouse: not found. [CHDB-repo], [CH-compression].
3. **Words/phrases.** Use the same schema and functions as the server only after the embedded core accepts them. Positional feature parity for the exact packaged core was not tested; keep the experimental label. [CHDB-release], [CH-text].
4. **Q12.** Same candidate n-gram/dictionary-index approaches, subject to the core version. [CH-text].
5. **Aggregates/traces.** Same typed columns, grouped span predicates and exact-rank checks as ClickHouse. Process embedding does not justify computing sums in Python. [CHDB-repo], [CH-quantile].
6. **Load.** Batch into the persistent table, include conversion and final persistence. Do not compare a transient in-memory table's load with durable servers. Wrapper-level durable acknowledgment guarantee beyond its embedded ClickHouse settings: not found. [CHDB-repo], [CH-durability].
7. **Caches.** Disable ClickHouse query and condition caches; inspect effective settings on the embedded connection. Additional chDB full-answer cache: not found. [CH-cache], [CH-condition].
8. **Memory.** Budget the host process, Python/Arrow buffers and ClickHouse together. No corpus-specific recommended limit found. [CHDB-repo].
9. **Unequal parts.** Report as an embedded-engine variant. SQL conversion and data transfer through the binding must be inside timing; network latency cannot be made identical to a server. Core feature parity remains untested.

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Add a persistent, pinned wrapper/core variant later | Measures storage, not a dataframe scan | [CHDB-release], [CHDB-repo] |
| No parity evidence | Port the tuned ClickHouse schema and verify every option/query | Wrapper version alone does not prove core behavior | [CHDB-release], [CH-text] |

## Quickwit

Local evidence: [launcher](../../bench/quickwit/run.sh), [mapping](../../bench/quickwit/index.yaml), [queries](../../bench/quickwit/query.mjs).

1. **Version.** Pin and latest release found: `0.9.3`. The stable docs identify the 0.9 line. 0.9 added composite aggregations; the release notes describe the DataFusion SQL work as a prototype outside normal release binaries. Do not assume SQL joins are available because SQL code exists. [QW-release].
2. **Disk.** The harness already stores input/output with `record: position`. Keep it. Defaults are ZSTD level 8 and 1,000,000-byte doc-store blocks. Smaller blocks improve selective retrieval but use more space; lower compression levels reduce ingest CPU. Keep `store_source:false` when explicit stored fields reconstruct the complete span, `fieldnorms:false`, and only necessary fast fields. Turning `stored:false` on the text would break Q4. [QW-index]. Wait for published splits and merges; use documented garbage collection before a frozen-size measurement. Sum published split bytes plus metastore and retained ingest files separately; the current index-directory `du` is not the full recoverable node. [QW-cli], [QW-node].
3. **Words/phrases.** Default tokenizer splits punctuation/whitespace and lowercases; `record:position` enables quoted phrase search. Do not use `en_stem`. The default long-token filter means arbitrary long words are not equivalent to an unlimited exact scan; record/adjust the tokenizer limits before real-text tests. Keep each phrase in one field. [QW-index], [QW-query].
4. **Q12.** Use a fielded term wildcard such as `input:*needle* OR output:*needle*` for an inside-word fragment, with escaping and exact count checks. This enumerates dictionary matches; it is not arbitrary raw substring search across separators. A separate n-gram tokenizer/index is a candidate where supported by the chosen mapping, but a documented best configuration for this workload was not found. [QW-query].
5. **Aggregates/traces.** Keep raw, fast trace/model/kind fields and numeric fast columns. Use time predicates to prune splits. Q7 currently makes three requests and uses a 65,000-bucket terms limit; retain the fail-on-truncation guard and use exhaustive composite pagination where the supported API permits it. No native cross-span join in the shipping binary was established. Terms top-N and percentile sketches must not silently substitute for exact full sets and nearest-rank answers. [QW-node], [QW-release], [QW-aggs].
6. **Load.** Local bulk ingestion is appropriate for the frozen load, but `grep ... || true` currently masks a failed command. Preserve the ingest exit status and check rejected/parsed counts. Include indexing, merge and publication completion. For API ingestion respect the request-size limit and distinguish commit/refresh visibility from durable receipt. A documented power-loss fsync guarantee for this exact local-ingest path: not found. [QW-cli], [QW-api].
7. **Caches.** Set `searcher.partial_request_cache_capacity: 0`; default is 64 MB. It caches partial query results. Fast-field, footer and split caches are data caches and can remain warm. [QW-node].
8. **Memory.** Today no explicit node limit. The documented defaults allocate memory across indexing heap, fast fields, footers and concurrent searches. Budget them together; the index heap defaults to 2 GB per indexing pipeline. Set concurrency/aggregation memory explicitly under the common container ceiling, rather than copying defaults intended for a larger node. [QW-index], [QW-node].
9. **Unequal parts.** The Elasticsearch-compatible API ignores update/delete actions and does not implement Elasticsearch-style document-ID deduplication. Delete-by-query tasks exist, but they do not prove immediate span upserts or score replacement. Extra mutation checks need a defined, timed protocol or an unsupported label. Exact percentile equivalence is not established. [QW-api], [QW-delete], [QW-aggs].

| today in our harness | change to | why | source |
|---|---|---|---|
| Partial-request cache left at default | Capacity 0 | Warm runs must compute partial answers again | [QW-node] |
| Positions already on | Keep positions; make compression/block defaults explicit | Phrase support is already configured correctly | [QW-index] |
| Local ingest failures swallowed | Preserve status, verify counts and publication | A failed load cannot produce a valid time | Local launcher, [QW-cli] |
| Bounded terms sets in Q7 | Exhaustive paging or explicit limit failure | No missing qualifying traces | [QW-aggs], [QW-release] |

## OpenObserve

Local evidence: [launcher](../../bench/openobserve/run.sh), [load and SQL](../../bench/openobserve/run.mjs).

1. **Version.** Pin and latest release found: `1.2.0`. Its release notes include substring-search correctness work. Current documentation is rolling; pin source when a setting matters. [OO-release].
2. **Disk.** Pinned config selects ZSTD as the default Parquet compression; codecs also include uncompressed, Snappy, Gzip, Brotli and LZ4. A user-configurable ZSTD level for this pin was not found. Keep raw columns and index only text/filter fields used by the workload. The harness forces 10-second file retention/flush behavior versus the documented 600-second default; smaller files increase file/index overhead (my reading). Compaction runs separately. Record row-group/file settings and wait for actual compaction, not only a stable file count. Count stream data/indexes, WAL and metadata DB; report cache and obsolete-file retention separately. [OO-config], [OO-env].
3. **Words/phrases.** Today `match_all` searches configured full-text fields. Q3 adds per-field `str_match`, which is a literal substring check, not general token-phrase equivalence. Docs describe full-text and phrase-prefix behavior, not proof that this expression gives the exact positional contract. Keep raw verification and test punctuation, repeated spaces, case, stop words and field boundaries. Pinned defaults omit tokens shorter than 2 or longer than 64; use minimum 1 and a documented/tested maximum suitable for the corpus. Do not claim full Unicode/token equivalence. [OO-text], [OO-config].
4. **Q12.** Docs support `match_all('*fragment*')` and literal `str_match`. The current Tantivy guide also documents `ZO_INVERTED_INDEX_LIKE_OPTIMIZER_ENABLED=true` for `%fragment%`: on full-text fields it requires one alphanumeric fragment in a top-level AND. Q12's OR across input/output may miss that optimization. Keep exact field rechecks; inspect plans before choosing a candidate/union rewrite. Short tokens and cross-token fragments need separate checks. [OO-text], [OO-index].
5. **Aggregates/traces.** Keep model/kind/IDs as scalar filter fields and token/cost/time values numeric. Current Q6/Q7 use SQL aggregation/subqueries, which is appropriate in shape. Partition primarily by time; do not partition by high-cardinality trace IDs without evidence. Exact nearest-rank percentiles, exact large integer cost sums and complete session/score replacement through the exposed API: not found in this pass. Treat them as implementation gates. [OO-stream], [OO-text], local SQL.
6. **Load.** Current 8 MiB JSON batches are byte-bounded. An official best batch size for 1–25 KB spans was not found. Include durable receipt, WAL drain and index/file visibility. Do not subtract a fixed settling delay unless separately reported. `ZO_WAL_FSYNC_DISABLED` defaults true; set false for the disk-synced tier. The current script does not set it. [OO-env], [OO-config].
7. **Caches.** `ZO_RESULT_CACHE_ENABLED=false` is already correct. Also set `ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false` explicitly; it defaults false in **v1.2.0**. Zeroing its entry-count limit does not disable it: pinned code replaces zero with a default. Leave ordinary data caches on for warm runs. [OO-config].
8. **Memory.** Today 4 GB. The docs' memtable and file thresholds share memory with query execution, compaction and indexing. Set total memory and these budgets consistently; no validated minimum for this corpus found. [OO-env].
9. **Unequal parts.** A full-text function plus literal substring check is not evidence of exact phrase semantics on all text. `ZO_FEATURE_QUERY_REMOVE_FILTER_WITH_INDEX` defaults true; set false for exact verification and inspect the executed predicate before timing. Docs warn that skipping verification can expand matches. Server-generated `_timestamp`, token limits and retention must not change the source workload. [OO-config], [OO-env], [OO-text], local mapping.

| today in our harness | change to | why | source |
|---|---|---|---|
| Full-result cache off | Keep off; explicitly disable inverted-index result cache too | Make repeat-query behavior auditable | [OO-config] |
| `match_all` plus `str_match` labeled phrase | Document candidate + literal recheck; establish token-phrase correctness first | Literal text and adjacent tokens differ | [OO-text] |
| Default token-length limits | Minimum 1; verify maximum and analyzer | Avoid silently omitting valid words | [OO-config] |
| 10-second files; stability wait | Document file policy; include completed compaction | Avoid tiny-file and settling artifacts | [OO-env] |
| No WAL fsync override | Explicit durability tier | Default durable acknowledgment is not established | [OO-config] |

## ParadeDB / pg_search

Local evidence: [launcher](../../bench/paradedb/run.sh), [schema, COPY and queries](../../bench/paradedb/run.mjs).

1. **Version.** Pin: `0.27.1-pg18`; latest extension release found: `0.27.1`. `USING bm25` remains an alias for `USING paradedb`; `key_field` became a no-op in 0.26. The harness already accounts for that change. Newer 0.26+ count acceleration is relevant: bitmap postings default on from 0.26.2 for newly built indexes. [PD-release], [PD-create], [PD-bitmap].
2. **Disk.** Keep the raw heap/TOAST for Q4. Avoid an unnecessary second columnar copy of large text; use `columnar=false` for prompt/output unless a checked plan benefits. Keep literal IDs and dimensions columnar, and numeric metrics columnar. Heap compression follows Postgres; a supported per-index ZSTD level/doc-store block knob for 0.27.1 was not found. [PD-columnar], [PD-config], [PG-toast]. Run VACUUM/ANALYZE after bulk load, as today. Do not force one segment: docs tie segment targets to parallel query workers and recommend REINDEX when changing that target. Count heap, TOAST, B-trees and the search index with `pg_total_relation_size`, and WAL/catalog separately. [PD-reads], [PG-size].
3. **Words/phrases.** Explicitly cast input/output to `pdb.simple` for non-alphanumeric splitting and lowercase, instead of relying on default Unicode word segmentation. No stemmer, stop-word or ASCII-folding filter. Keep positions and use field-specific `pdb.term` / `pdb.phrase` with OR across fields. A term query does not tokenize its argument. Unicode word boundaries, long-token filters and arrays need separate equality tests. [PD-simple], [PD-term], [PD-phrase], [PD-filters].
4. **Q12.** Documented choices are a term-regex query for a fragment inside a token, or an additional fixed-width `pdb.ngram(3,3,'positions=true')` field with tokenized phrase search for exact substrings. Variable-width n-grams do not support positions; plain gram conjunction can match scattered grams. Keep the ordinary word index too. Extra grams add load and disk cost; best gram length here is not measured. [PD-ngram], [PD-regex].
5. **Aggregates/traces.** Today's search index includes spanId, input, output, spanType and startedAt. Add traceId, userId, model, token counts, error flag, duration and integer cost where pushdown needs them. Examine plans for native aggregate/join pushdown. Aggregate pushdown needs a ParadeDB predicate; docs show `pdb.all()` when no text filter is needed. Keep transaction visibility checks; `raw` or threshold-based visibility can count dead rows. Retain B-trees justified by Q4/Q5. Use typed columns for buckets/top-N and PostgreSQL exact rank logic for exact percentiles; the search-index percentile aggregate is approximate. [PD-columnar], [PD-aggs], [PD-percentiles], [PG-aggregates].
6. **Load.** COPY before index construction is already the appropriate bulk path. Charge build, VACUUM and CHECKPOINT. Keep PostgreSQL WAL/fsync and synchronous commit enabled for durable comparison; UNLOGGED is a separate variant. Batch-size superiority over the current streamed COPY was not found. [PG-load], [PD-guarantees], [PG-wal].
7. **Caches.** A full query-result cache to disable was not found in the documented extension settings. Mutable-segment cache and persistent bitmap postings are cached/built index structures, not saved answers to a query. Do not disable the bitmap optimization merely because it accelerates counts. Check that no proxy adds a result cache. [PD-config], [PD-bitmap].
8. **Memory.** Today: 4 GB container, 1 GB shared buffers, 64 MB work memory, 1 GB maintenance memory, 1 GB shared-memory mount. Docs recommend shared buffers near 25% and sufficient parallel workers/segments; `work_mem` can apply per operation and worker. Keep headroom for TOAST, search execution and builds; `effective_cache_size=3GB` is an estimate, not an allocation. No measured minimum here. [PD-reads], [PG-memory].
9. **Unequal parts.** Approximate percentile output cannot replace exact ranks. The extension version and underlying PostgreSQL version are two separate pins. Default Unicode segmentation is not identical to the requested punctuation split. Adding all fields costs space; do not present a text-only index's disk size beside a fully pushed-down aggregate variant. [PD-percentiles], [PD-columnar], [PD-simple].

| today in our harness | change to | why | source |
|---|---|---|---|
| Few columns in BM25 index | Add required literal/columnar dimensions and metrics | Allow filtering, aggregates and joins to use the search executor | [PD-columnar], [PD-aggs] |
| Default tokenizer | Explicit `pdb.simple`, positions and no language filters | Match the benchmark's token rules | [PD-simple], [PD-phrase] |
| No Q12 | Fixed n-grams with positions or checked term regex | Exact substring path without weakening Q3 | [PD-ngram], [PD-regex] |
| COPY, VACUUM, CHECKPOINT | Keep; select segment target with worker count | Correct bulk path; one segment can reduce parallelism | [PD-reads], [PG-load] |

## Elasticsearch

Local evidence: [launcher](../../bench/elasticsearch/run.sh), [mapping, bulk API and queries](../../bench/elasticsearch/run.mjs).

1. **Version.** Pin and latest release found: `9.5.7`. Current 9.5 docs include columnar modes and text doc values. Treat these as a separate schema experiment, not settings assumed to exist in older Elasticsearch or OpenSearch. [ES-release], [ES-columnar].
2. **Disk.** Set `index.codec: best_compression` for a size-focused variant; current Elasticsearch uses ZSTD. Disable text norms when scoring is unused. Keep numeric/keyword doc values required for sorting and sums; remove redundant index/doc-value copies only when no query needs them. [ES-disk], [ES-settings]. Keep complete `_source` for retrieval/updates unless an alternative stored representation demonstrably reconstructs every original field. Synthetic `_source` can change representation and has feature/licensing conditions. Test sort `(startedAt DESC, spanId ASC, traceId ASC)` for newest-first lists versus trace-local sorting; no one order wins all queries. Force merge to one segment only after writes stop, include its cost and temporary space, then flush. Current `primaries.store.size_in_bytes` excludes translog; add translog and metadata to the recoverable total. [ES-source], [ES-sort], [ES-merge], [ES-stats].
3. **Words/phrases.** Standard text has positions, but Unicode standard tokenization is not literally “split all punctuation.” Define a pattern tokenizer for the agreed boundaries plus lowercase only, no stop or stem filters; for the ASCII corpus, `[A-Za-z0-9]+` token matching is a possible explicit contract. Use `match_phrase` with slop 0 separately on input/output. `index_phrases:true` adds a two-token index that can accelerate exact phrases at extra disk/write cost. Keep ordinary positions; `index_options:docs` loses phrases. [ES-pattern], [ES-text].
4. **Q12.** A `wildcard` field is documented for large, high-cardinality machine text and wildcard/regex searches. It indexes grams and checks full values. Use a separate field or a clearly charged replacement layout; avoid a keyword subfield with `ignore_above` silently dropping long prompts. A wildcard query against a word field only matches terms, not arbitrary raw substrings. [ES-wildcard].
5. **Aggregates/traces.** Keep keyword dimensions and integer metrics with doc values. One shard avoids distributed terms truncation, not caller size limits. **Q7 uses `bucket_selector` inside `composite`; current docs explicitly say this is unsupported.** That is a documentation/harness conflict, not an observed failure here. Use exhaustive composite pages with client filtering of returned per-trace counts, or a charged trace-summary index; time every request and set `client_side` for the former. Do not use bounded terms as all traces. Date histograms/top-N sums fit native aggregations. Metric percentiles are approximate. Exact ranks and large integer-cost sums need checked alternatives; older 8.19 docs explicitly warn about double precision, and 9.5.7 behavior needs verification. [ES-composite], [ES-percentiles], [ES-aggs].
6. **Load.** Today's 16 MiB bulk batches, one shard, zero replicas, refresh `-1`, then refresh/merge/flush are sensible for a frozen load. Docs advise measuring bulk size up to a plateau and avoiding very large requests; there is no universal best row count. Preserve `_id` identity for extra updates; auto IDs used today make append fast but do not replace the same span. Keep `index.translog.durability=request`; async is a different durability tier. Refresh exposes data but is not itself an fsync guarantee. [ES-load], [ES-translog].
7. **Caches.** `index.requests.cache.enable=false` is already set. Also pass `request_cache=false` and set `index.queries.cache.enabled=false` at creation for the strict intermediate-answer-free run. The query cache stores filter results. Keep filesystem/page caches warm. [ES-request-cache], [ES-query-cache].
8. **Memory.** Today: 4 GB cgroup, 2 GB heap. Elasticsearch recommends at most half available memory for heap, leaving space for native memory and filesystem cache. Keep equal Xms/Xmx if setting them manually, and verify container awareness. Do not use disabled disk watermarks as a substitute for enough merge space. An adequate limit for these large-text data was not measured. [ES-heap], [ES-merge].
9. **Unequal parts.** Native percentile sketches are not exact nearest rank. Synthetic/columnar source modes must pass round-trip and mutation tests. A join or trace summary changes schema/write work; it must be counted. Current Q2 requests exact total hits as well as newest 50; remove that extra work if the contract does not request it. [ES-percentiles], [ES-columnar], local Q2.

| today in our harness | change to | why | source |
|---|---|---|---|
| Default codec, norms on | `best_compression`, norms off, positions retained | Avoid relevance-only overhead; test compressed reads | [ES-disk], [ES-text] |
| Default analyzer | Explicit boundary tokenizer + lowercase | Avoid hidden Unicode/word-boundary differences | [ES-pattern] |
| Request cache off only | Request and filter-result caches off | No reused predicate answers | [ES-request-cache], [ES-query-cache] |
| Q7 composite + bucket selector | Resolve documented incompatibility; paginate complete per-trace counts or use a charged summary | A documented query path must work before timing | [ES-composite] |
| `_source` and ordinary text | Keep safe baseline; separate columnar/phrase-shingle/wildcard variants | Each changes disk and query cost | [ES-columnar], [ES-text], [ES-wildcard] |
| Store bytes only | Add translog and metadata separately | Durable-store size is larger than Lucene store bytes | [ES-stats] |

## OpenSearch

Local evidence: no separate OpenSearch harness or pin in [bench](../../bench/).

1. **Version.** Latest release found: `3.10.1`. Do not call an Elasticsearch 9.5 run an OpenSearch result. [OS-release].
2. **Disk.** The important codec difference: OpenSearch documents `best_compression` as zlib, plus `zstd` and `zstd_no_dict` with levels 1–6. Higher levels trade write CPU for size; dictionary use can affect random reads. Test ZSTD under an explicit codec/level, retain positions, disable unused norms, and keep required source/doc values. Elasticsearch 9.5 columnar modes are not established as OpenSearch features. Force merge a frozen index and flush, accounting for translog and metadata. [OS-codecs], [OS-maintenance].
3. **Words/phrases.** Explicit custom analyzer with punctuation/whitespace splitting and lowercase; positional text plus per-field zero-slop `match_phrase`. No language analyzer or stop filter. [OS-analyzers], [OS-phrase].
4. **Q12.** The documented `wildcard` field is a candidate for machine-generated strings; verify its exact behavior and long-value handling on 3.10.1. A keyword wildcard with a length cutoff is not safe for long prompts. [OS-wildcard].
5. **Aggregates/traces.** Port keyword/numeric columns and exhaustive bucket enumeration; count all client join calls or use a charged trace-summary index. Metric percentiles use approximate sketches. The separate `percentiles_bucket` operator is documented as exact over buckets; that does not establish scalable exact per-span nearest rank. Verify rank conventions and bucket limits before using it. [OS-aggregations], [OS-percentiles], [OS-percentiles-bucket].
6. **Load.** Bulk API, one primary, zero replicas and refresh disabled during the frozen load are documented options. Restore visibility, merge and flush inside the load envelope. Keep `index.translog.durability=request`; `async` permits acknowledged data loss since the last sync. [OS-bulk], [OS-settings].
7. **Caches.** Set `index.requests.cache.enable=false`, pass `request_cache=false`, and set `index.queries.cache.enabled=false` at creation. The last control disables cached filter results. Inspect effective settings and counters. Keep ordinary page/reader caches. [OS-cache], [OS-settings].
8. **Memory.** Give heap and filesystem cache room under the same total budget; OpenSearch's install guidance recommends half system RAM as heap. Record the effective JVM and cgroup limits. [OS-memory].
9. **Unequal parts.** Codec names differ between forks. Exact percentile support and Elasticsearch's newer columnar layout cannot be assumed. This engine is **not implemented/not tested** here. [OS-codecs], [OS-aggregations].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Separate pinned 3.10.1 variant | Forks no longer have identical features or defaults | [OS-release] |
| No codec comparison | Explicit ZSTD candidate and complete source | Smaller storage must still return the full text | [OS-codecs] |
| No cache controls | Request and filter-cache controls, effective-setting check | Prevent cached-answer timing | [OS-cache] |

## DuckDB with FTS

Local evidence: [schema/load/queries and scan variants](../../bench/duckdb/run.mjs), [Node package pin](../../package.json).

1. **Version.** Pin: `@duckdb/node-api 1.5.2-r.2`. Latest engine release found: `2.0.1`; the stable docs are now 2.0 LTS. Engine, Node binding and downloaded FTS extension must each be recorded. 2.0 FTS docs add `incremental=1` for trigger-maintained inserts/deletes; do not describe all current FTS as permanently static. [DU-release], [DU-fts].
2. **Disk.** DuckDB selects column compression automatically. Keep automatic compression as the primary baseline; FSST/ZSTD settings are candidates, not a guaranteed smaller format. 2.0 exposes `force_compression`, and a ZSTD minimum string-length setting; availability in 1.5.2 must be checked. Order rows to aid compression/zonemaps, with trace locality versus time pruning as separate candidates. Checkpoint before measuring database plus WAL. A checkpoint reclaims reusable space but a compact export/reimport is a different timed operation. [DU-config], [DU-index], [DU-checkpoint]. FTS dictionary/posting codec/position controls equivalent to Tantivy: not found in its documented API. [DU-fts].
3. **Words/phrases.** Harness already sets `stemmer='none', stopwords='none'`. Also set `strip_accents=0`, lowercase explicitly and a tokenizer regex matching the agreed corpus. Default FTS ignores non-ASCII letters. The documented retrieval API is BM25/conjunctive terms; a native positional phrase operator was not found. Today's candidates plus `contains(input, phrase) OR contains(output, phrase)` preserve a literal string, not every punctuation/spacing-equivalent token phrase. Add a correct per-field token-boundary recheck if token phrases are the contract; include its cost. [DU-fts].
4. **Q12.** `contains`/`LIKE` scan is the documented safe path. An official FTS trigram/wildcard index for arbitrary substrings was not found. Do not call the FTS word index an acceleration for inside-word text. [DU-text], [DU-fts].
5. **Aggregates/traces.** Typed integers, SQL grouped sums, EXISTS/self-joins and time buckets fit this engine. Use integer/DECIMAL costs and exact discrete/rank aggregation. Add an ART index only for selective equality, such as trace lookup; it does not generally accelerate grouped aggregation. Ordered input helps zonemaps; record its conversion cost. Materialized summaries must be maintained and charged. [DU-index], [DU-aggregates].
6. **Load.** Existing `CREATE TABLE AS SELECT` over JSON then FTS construction is a bulk path. COPY/Arrow can avoid row-at-a-time inserts, but charge conversions. Include CHECKPOINT/close. 2.0 documents `fsync_mode=STANDARD|NONE|FULL`; FULL matters for macOS full-sync semantics. Do not project that option onto 1.5.2 without verification. [DU-load], [DU-config].
7. **Caches.** A built-in cache of complete SQL answers was not found in the configuration reference. Buffer, external-file and metadata caches are not full-answer caches. Prepared statements may reuse plans, not answer rows. Keep the first-process/seven-warm protocol. [DU-config].
8. **Memory.** Today's direct harness has no explicit memory/thread cap. Set `memory_limit`, threads and temp-directory space under the common budget. DuckDB's memory limit is not a total process cap; some allocations are outside it, and blocking joins/sorts/aggregates can spill. A lower thread count may reduce peak memory. [DU-memory].
9. **Unequal parts.** Native indexed phrase search was not found. Exact candidate rechecking is a valid implementation only if charged and correct. 1.5-era FTS requires explicit maintenance/rebuild after updates; for 2.0 use the documented incremental mode and verify replacement behavior and trigger overhead. [DU-fts], [DU-fts15].

| today in our harness | change to | why | source |
|---|---|---|---|
| No stemming/stop words, default accent/ignore settings | Explicit accent, lowercase and boundary rules | Preserve the requested tokens | [DU-fts] |
| Conjunctive FTS plus literal substring phrase | Correct token-phrase recheck, clearly labeled | Candidate intersection does not prove order/adjacency | [DU-fts] |
| No equality index, no resource caps | Check selective ART for Q4; cap memory/threads | Give trace lookup a suitable index and make budgets equal | [DU-index], [DU-memory] |
| 1.5.2 binding | Separate 2.0.1 upgrade; record extension version | Incremental FTS and fsync options changed | [DU-release], [DU-fts] |

## SQLite FTS5

Local evidence: [launcher](../../bench/sqlite/run.sh), [external-content FTS, load and queries](../../bench/sqlite/run.mjs).

1. **Version.** Latest stable found: `3.54.1`. Harness uses Node 24's bundled `node:sqlite`, not an exact SQLite pin; it records `sqlite_version()` when run. Actual linked version in this checkout was not executed or established. Pin Node/build and record compile options before comparing releases. [SQ-release], local harness.
2. **Disk.** External-content FTS already avoids a duplicate raw-text table. Keep full detail for positions; test `columnsize=0` because BM25/document length is not needed. Contentless FTS alone cannot return Q4 text. FTS `pgsz` changes index leaf-page targets, separately from database page size; no best value found. FTS `optimize` already runs. Ordinary VACUUM can remove free database pages after changes, at rewrite cost; include it only in the frozen-compacted variant. Count database/WAL/SHM separately after `wal_checkpoint(TRUNCATE)`. Core SQLite has no transparent text-compression codec setting identified here. [SQ-fts], [SQ-vacuum], [SQ-pragma].
3. **Words/phrases.** Keep separate columns and positional MATCH phrases. Explicit `unicode61 remove_diacritics 0` preserves accents; default Unicode token categories differ from all-punctuation splitting, so test separators. Do not use Porter. Removing FTS detail disables required positional behavior. [SQ-fts].
4. **Q12.** Add an external-content trigram FTS table for LIKE/GLOB candidates. Shorter-than-three-character searches fall back to scans; case-sensitive trigram indexing supports GLOB rather than LIKE. A detail-reduced trigram index can save space for LIKE use, but is not a replacement for the full-detail word index. [SQ-fts].
5. **Aggregates/traces.** Retain B-trees for trace identity and user/time lists. SQL EXISTS/grouping implements independent span predicates. Use integer costs and window rank logic for exact percentiles; do not rely on a percentile extension being compiled into Node. SQLite's percentile functions also distinguish continuous/discrete conventions; the benchmark's integer rank is authoritative. [SQ-window], [SQ-percentile], local schema.
6. **Load.** Prepared inserts inside transactions, then FTS `rebuild`, are appropriate; today's 5,000 rows/transaction is a harness choice, not a documented optimum. WAL `synchronous=NORMAL` is not durable per acknowledgment across power loss. Use FULL for that tier, and on macOS record `fullfsync`/checkpoint full-sync policy. Keep transaction boundaries comparable and include final checkpoint. [SQ-transactions], [SQ-wal], [SQ-pragma].
7. **Caches.** No complete-answer cache was found in core SQLite/FTS5 documentation. Page cache and prepared statements do not save query result sets. Set the same deliberate cache budget in the query connection: today's 256 MiB load cache does not carry into the reopened query process. [SQ-pragma], local code.
8. **Memory.** Negative `cache_size` specifies a KiB target, not a whole-process ceiling. `temp_store=MEMORY` can add memory for sorts/joins. Apply the common total limit and record cache/temp settings; no corpus-specific recommendation was found. [SQ-pragma].
9. **Unequal parts.** FTS Unicode normalization must be explicit. External-content updates need transactional triggers or correct delete/insert maintenance; updating only the base table leaves search wrong. Native text compression and an unlimited configurable tokenizer equivalent were not found. [SQ-fts].

| today in our harness | change to | why | source |
|---|---|---|---|
| External-content full-detail FTS | Keep; test `columnsize=0` | Preserve phrases/raw retrieval while removing unused length metadata | [SQ-fts] |
| Default Unicode accent folding | `remove_diacritics 0` | Avoid changing words | [SQ-fts] |
| NORMAL sync, larger cache only during load | Explicit durability tier; set query cache budget too | Compare like acknowledgments and memory | [SQ-pragma], [SQ-wal] |
| No substring index | Additional trigram FTS for Q12 | Documented substring acceleration | [SQ-fts] |

## LanceDB

Local evidence: [launcher](../../bench/lancedb/run.sh), [Arrow schema, indexes and queries](../../bench/lancedb/run.mjs), [package pin](../../package.json).

1. **Version.** Node package pin: `0.41.0`; latest project release found: `0.42.1`. Confirm the corresponding Node artifact and embedded Lance version before upgrading. Use Embedded docs, not Enterprise SQL features accidentally reached through a redirect. [LA-release], [LA-versions].
2. **Disk.** Today's code already compacts and cleans old versions before/after index construction. Keep all live fragments, manifests and scalar/FTS indexes in the size. Report retained versions separately; cleanup is not free and removes time-travel history. [LA-compact], [LA-guarantees]. Lance format 2.2 documents LZ4 for larger blocks and configurable dictionary-value compression; do not assume Parquet codec settings apply. Pin the actual file format. Best text codec/level in the 0.41 Node API: not found. [LA-format]. FTS default posting block size is 128; 256 opts into experimental V3 according to the Embedded docs. Keep the default for the supported baseline; disabling positions is not an acceptable Q3 size optimization. [LA-fts-index].
3. **Words/phrases.** The harness already uses `withPosition:true`, simple tokenizer, lowercase, no stemming, no stop-word removal and no ASCII folding. Keep these. Explicitly address `maxTokenLength`: Embedded docs default to 40, so long words may be omitted. Use field-specific phrase queries, not an AND of words. [LA-fts-index], [LA-search].
4. **Q12.** Prefer the documented scalar **FM** index with `contains(col,'needle')`; it searches raw-byte substrings without BM25. The docs show TypeScript `Index.fm()`. A scalar NGRAM index is another candidate for contains/LIKE/regex; short needles cannot use trigrams, and binding availability differs (Rust 0.41 supports it; Python 0.41 does not). Verify the Node API before choosing NGRAM. Charge both index builds/bytes and retain the separate positional word index. Best FM-versus-NGRAM tradeoff here: not measured. [LA-scalar].
5. **Aggregates/traces.** Existing B-tree trace/time and bitmap low-cardinality indexes are sensible. Q6 currently reads model/inputTokens/outputTokens for every qualifying row and sums in JavaScript: label it **client aggregate, outside SPEC**. A native Embedded Node grouped-sum/percentile/join API sufficient for all extras was not found. Enterprise SQL is a separate product/configuration; DuckDB/DataFusion over Lance is a separate combined-engine variant, not LanceDB-alone Q6. Current Q7 joins sets client-side; charge all requests and result materialization. [LA-scalar], [LA-sql], local Q6/Q7.
6. **Load.** Current Arrow batches cap bytes at 64 MiB or 50,000 rows. Prefer a streamed Arrow/batch input over many tiny table commits; build indexes after bulk data and verify no unindexed rows remain. The exact best batch size is not documented for this corpus. Include optimize, cleanup and visibility. Atomic table commit is documented, but a local power-loss/fsync mode equivalent to the disk tier was not found. [LA-ingest], [LA-fts-index], [LA-guarantees].
7. **Caches.** A complete-answer cache in Embedded Node was not found. Index/metadata caches are not the same as Enterprise result or distributed execution features. Record connection cache settings and retain ordinary data caches for warm runs. [LA-versions], [LA-scalar].
8. **Memory.** No common process cap today. Include Node/Arrow materialization and native index memory. `limit(countRows())` can fetch/rank every match; small retrieval top-K examples do not establish adequate memory for exact counts. Corpus-specific sizing recommendation: not found. [LA-search], local `text()` helper.
9. **Unequal parts.** BM25 retrieval with a huge limit is not a count-only API and may rank unnecessarily; a suitable exact native count path over FTS was not established. Keep the honest adapter label rather than cap matches. Q6 is not compliant today. Updates, score replacement and exact rank extras are unimplemented. [LA-search], local queries.

| today in our harness | change to | why | source |
|---|---|---|---|
| Positional simple FTS with language transforms off | Keep; explicitly set/verify token-length bound | Main phrase settings are already appropriate | [LA-fts-index] |
| Q6 sums raw rows in JavaScript | Mark outside SPEC; investigate native API or label a combined engine | Computation must occur in the measured engine | Local Q6, [LA-sql] |
| Counts/newest use ranked FTS with row-count limit | Find an exhaustive count/order path; otherwise disclose all-hit adapter cost | Never trade correctness for a smaller top-K | [LA-search] |
| No Q12 index | Scalar FM + contains; evaluate NGRAM where the binding supports it | Documented raw-substring indexing | [LA-scalar] |
| Aggressive version cleanup | Keep only in declared frozen variant; record removed history and time | Snapshot retention changes disk comparison | [LA-compact], [LA-guarantees] |

## GreptimeDB

Local evidence: [launcher/config](../../bench/greptimedb/run.sh), [DDL, COPY and queries](../../bench/greptimedb/run.mjs).

1. **Version.** Pin: `1.3.1`; latest release found: `1.3.2`. The 1.3 line changed full-text semantics/index use: Tantivy no longer accelerates `matches_term`, and older Bloom index formats must be rebuilt. 1.3.1 also restored periodic local WAL sync. Retain these correctness fixes. [GT-release], [GT-1.3], [GT-1.3.1].
2. **Disk.** Parquet SSTs encode columns; full-text/inverted data adds index files. A supported per-text ZSTD level in the reviewed 1.3 configuration was not found. Tune `max_row_group_row_count` only with a space/read-memory comparison: default 102,400 rows can be large for wide prompts, while smaller groups add metadata. Keep time-window compaction and a sensible output-file target; avoid tiny artificial partitions. Count SSTs and Puffin/index data without double-counting, then manifests/WAL separately. Current directory size also includes logs. [GT-create], [GT-persistence], [GT-ssts], [GT-index-meta], [GT-config].
3. **Words/phrases.** **Today Q1/Q2/Q8 call `matches_term` while DDL selects `backend='tantivy'`. Current docs say that scans.** Use `matches()` with the Tantivy backend for indexed words and quoted phrases, or compare a separate Bloom + `matches_term` variant. Pinned 1.3.1 source resolves the analyzer: `English` builds SimpleTokenizer plus LowerCaser when case-insensitive; it adds no stemmer or stop filter. Keep `case_sensitive=false` and verify actual Unicode boundaries against the contract. [GT-index], [GT-1.3], [GT-analyzer-source].
4. **Q12.** Bloom acceleration of LIKE requires an extractable complete term/Han bigram. Docs explicitly say `LIKE '%error%'` has no guaranteed word boundary and is not accelerated. That is the shape of Q12. Keep a scan unless a supported exact regex/other path is established; a dedicated arbitrary-substring n-gram option was not found. [GT-index].
5. **Aggregates/traces.** Keep typed metrics and time index. Trace ID first in the primary key favors trace locality. `append_mode=true` is fine for the immutable base load but not replacement tests. For updates, identity includes primary key and time; design stable identity or timed delete/reinsert so changed timestamps do not retain the old span. Use SQL joins/EXISTS for independent span predicates, exact rank/window SQL for percentiles where supported, and integer/DECIMAL costs. Complete extra-query syntax/plan equivalence was not tested. [GT-design], [GT-create], local schema.
6. **Load.** COPY JSON plus flush/compact is already a bulk path. Include flush, index completion and compaction, and check failed/rejected rows. Set `[wal] sync_write=true` for durable local acknowledgment; default false permits recent acknowledged data loss. Never use `skip_wal` for the comparable durable tier. [GT-copy], [GT-config], [GT-wal].
7. **Caches.** Pinned config exposes `selector_result_cache_size`, `range_result_cache_size`, `prefilter_result_cache_size`, and `[region_engine.mito.index].result_cache_size`. Set result-cache capacities to zero where supported and verify effective config/counters; keep page/vector/metadata caches. The first three explicitly document zero as disabled. Zero-disable behavior of the index-result cache needs confirmation before the run. A SQL-wide final-answer cache was not found. [GT-config], [GT-explain].
8. **Memory.** Today 4 GB and scan limit 75%. This is not a total limit: query pool, write buffers, compactions and caches also consume memory. Pinned source documents a separate `query.memory_pool_size` and a default scan budget of 25% of cgroup memory. Reduce the overcommitted combination, permit bounded spill, and size wide-text row groups. Exact sufficient values are not measured. [GT-config], [GT-create].
9. **Unequal parts.** Bloom's skip behavior does not make it a positional index. Q12 may scan. Unicode boundary checks, exact extra percentiles, and update identity remain gates. Do not convert “not implemented” into an engine limitation. [GT-index], local schema.

| today in our harness | change to | why | source |
|---|---|---|---|
| Tantivy backend + `matches_term` | `matches()` for Tantivy; separate Bloom variant | Current word query bypasses the selected index | [GT-index] |
| Result-cache defaults | Disable selector/range/prefilter/index-result reuse | Repeated queries must recompute answers | [GT-config] |
| Scan budget 75% of 4 GB | Budget scan + query + write/cache overhead together | Current setting leaves little room for other allocations | [GT-config] |
| Append-only rows | Explicit replacement protocol for extra tests | Append does not satisfy upsert semantics | [GT-create] |
| Full directory `du` | SST/index live total and recoverable total | Separate logs/WAL from live dataset | [GT-ssts], [GT-index-meta] |

## Apache Doris

Local evidence: [FE/BE launcher](../../bench/doris/run.sh), [DDL, Stream Load and queries](../../bench/doris/run.mjs).

1. **Version.** Pin and latest release found: `4.1.5`. This release disallows creation of V1 inverted indexes; choose V2/V3. It also adds analyzer/n-gram controls and index-file correctness fixes. [DO-release], [DO-index].
2. **Disk.** Explicitly select `compression=ZSTD` rather than rely on an installation default. Current 4.x docs recommend it as a balanced choice; codec level control for this exact table path was not established. Record storage and inverted-index format. Retain `support_phrase=true`. A documented norms-off storage control for this pin was not found; score-free queries alone do not prove norms are absent. [DO-compression], [DO-scoring]. Log guidance recommends time-oriented compaction and discusses page/index cache tradeoffs; its large-server numbers are not suitable 4 GB settings. Existing full compaction is timed, but its version-count polling can time out without rejecting the run: require completed tasks. Count live tablet/index bytes plus FE catalog and required logs separately; BE directory alone is incomplete. [DO-log], local code.
3. **Words/phrases.** Current English parser plus `support_phrase=true` needs explicit lowercase/no-stop-word settings. Prefer a custom `char_group` tokenizer splitting whitespace/punctuation plus lowercase only, or a verified simple equivalent. No stem/stop filters. Use `MATCH_ANY` for a word and `MATCH_PHRASE` at zero slop per field. Do not substitute phrase-prefix search. [DO-analyzer], [DO-index].
4. **Q12.** Add `NGRAM_BF` to each raw text field and query exact LIKE. Docs suggest starting at `gram_size=3`, `bf_size=1024`, then measuring; smaller query fragments cannot use larger grams. Enable the documented function pushdown where needed. It is a Bloom skip index, so candidates still need exact evaluation. More bits reduce false positives at extra disk cost. [DO-ngram].
5. **Aggregates/traces.** Duplicate-key `(traceId,startedAt)` with four hash buckets is an immutable-load choice. For extra updates use a unique-key merge-on-write table with a real span identity and deterministic version handling; do not let a changed time create a second span. Trace hashing can aid colocated grouping; time partitions serve retention. Separate typed model/token/duration/cost columns and materialized aggregates are appropriate candidates; account for all views. Exact percentiles require exact SQL/rank behavior, not `percentile_approx`. [DO-model], [DO-mv], [DO-percentile].
6. **Load.** Current 32 MiB Stream Load batches are bounded and already bulk. Keep synchronous publication for the comparison. Group commit/asynchronous acknowledgment is a separate durability path. Check loaded/filtered/rejected row counts, idempotent labels on retries, and publish completion. Pinned BE source defaults `sync_file_on_close=true` but `sync_tablet_meta=false`; record the FE/BE persistence policy rather than equating one-replica success with strongest host-crash durability. [DO-load], [DO-be-source].
7. **Caches.** Today's `enable_sql_cache=false` is incomplete documentation. Explicitly disable SQL and partition result caches, pipeline aggregation cache (`enable_query_cache=false`), and condition cache (`enable_condition_cache=false`). The pinned BE also has `inverted_index_query_cache_limit` for match bitmaps; disable it using a verified zero-capacity setting or another supported control. Do not turn off `enable_inverted_index_query`, which disables the index itself. Keep reader/page caches for warm runs. [DO-sql-cache], [DO-cache], [DO-condition], [DO-be-source].
8. **Memory.** Today FE and BE share 4 GB, FE roughly one quarter and BE limit 65%, leaving little room for native overhead and clients. Set both limits under a common total; query memory and compaction also compete. Do not copy the log guide's 32-core thread counts. A sufficient 4 GB configuration for the heavy profile is not measured. [DO-log], local launcher.
9. **Unequal parts.** Duplicate-key tables do not satisfy replacement tests. Approximate percentile sketches are not exact ranks. Tokenization and bitmap-cache controls require effective-setting proof. A compaction timeout is an incomplete load, not a successful optimized-size result. [DO-model], [DO-percentile], local polling.

| today in our harness | change to | why | source |
|---|---|---|---|
| English parser, positions on | Keep positions; explicit no-stop/no-stem tokenizer | Prevent language defaults changing answers | [DO-analyzer], [DO-index] |
| Only SQL cache explicitly off | Disable other result/condition/bitmap caches | Warm calls can reuse intermediate answers | [DO-cache], [DO-condition], [DO-be-source] |
| No substring index | NGRAM_BF + exact LIKE | Documented Q12-shaped acceleration | [DO-ngram] |
| Implicit codec; BE-only size | Explicit ZSTD; include FE/required state separately | Comparable compressed and recoverable sizes | [DO-compression], [DO-be-source] |
| Compaction polling may expire silently | Require completion or mark incomplete | Size/time must use a known state | Local harness |

## PostgreSQL GIN / tsvector

Local evidence: [launcher](../../bench/postgres/run.sh), [GIN expression, COPY and SQL](../../bench/postgres/run.mjs).

1. **Version.** Pin: `18.7`; latest major stable found: `19.0`, released 2026-11-19. 19 adds REPACK, I/O/planner changes and disables JIT by default. These may affect size/load/query behavior; no new positional GIN feature eliminating the limitations below was found. Keep 18.7 and 19 results separate. [PG-release], [PG-19].
2. **Disk.** TOAST compresses large text. Compare explicit `COMPRESSION pglz` and `lz4` where the build supports LZ4; do not assume LZ4 is smallest. Keep EXTENDED storage to allow compression; EXTERNAL trades space for some substring access. GIN stores lexemes, not the complete positional vector: storing generated vectors adds heap/TOAST bytes but avoids reparsing original text for phrase rechecks. Do not `strip()` positions to shrink a phrase benchmark. [PG-toast], [PG-memory], [PG-index], [PG-text]. VACUUM/ANALYZE and CHECKPOINT already run. VACUUM FULL/CLUSTER (or 19 REPACK) rewrite and need time/temporary space; use only in a declared compacted variant. Count `pg_total_relation_size` including TOAST/indexes and add WAL/catalog separately. [PG-vacuum], [PG-size], [PG-19].
3. **Words/phrases.** Today's `to_tsvector('simple', input || ' ' || output)` can form a phrase across fields. Use separate stored/generated vectors and GIN indexes, queried with OR. `simple` lowercases without stemming, but the built-in parser recognizes URLs/emails/hyphenated forms rather than splitting every punctuation mark. Normalize an indexed search copy or use a suitable parser, preserving raw text for Q4; exact Unicode parity is not established. [PG-text], [PG-parser], [PG-dictionaries]. Positional limits matter: positions cap at 16,383 and at most 256 occurrences per lexeme are retained; lexemes are below 2 KB and tsvectors below 1 MB. Wide/repetitive prompts can therefore give wrong phrase counts unless checked or routed to exact scan. [PG-limits].
4. **Q12.** `pg_trgm` GIN/GiST indexes support LIKE/ILIKE and regex, followed by exact rechecks. Add only where substring queries justify the space. Patterns without extractable trigrams degenerate to broad scans; GIN versus GiST and GiST signature length need measurement. [PG-trgm].
5. **Aggregates/traces.** Typed BIGINT token/nano-cost columns, B-trees on trace identity and user/root time, SQL EXISTS or grouped predicates, and date buckets are appropriate. Add BRIN/time ordering only if physical correlation supports it. For exact nearest rank use integer rank/window logic, or prove `percentile_disc` matches all contract edge cases. Precomputed trace/session totals are optional charged views, not free query answers. [PG-aggregates], [PG-brin], local SQL.
6. **Load.** COPY, then build indexes, then ANALYZE is already the documented fast path. Increase maintenance memory/WAL headroom within the shared budget. Preserve fsync, full-page writes and synchronous commit for durable acknowledgment; UNLOGGED or disabling WAL is a separately named benchmark. Flush the GIN pending list through maintenance before a frozen read comparison. [PG-load], [PG-wal], [PG-gin].
7. **Caches.** No complete-answer cache was found in core PostgreSQL configuration. Shared buffers, OS cache and cached plans are not saved result rows. Do not add an external query-cache extension/proxy. [PG-memory], [PG-prepare].
8. **Memory.** The 4 GB/1 GB shared-buffer configuration is close to the docs' 25% starting recommendation. Work memory is per sort/hash operation and can multiply across parallel workers; effective-cache-size is an estimate. Keep room for OS caching, TOAST, maintenance and client buffers. A workload-specific optimum was not found. [PG-memory].
9. **Unequal parts.** The positional cap cannot be removed by a GIN setting. Exact phrase handling of long repetitive text needs fallback scanning and charged cost. Separate-field vectors fix field crossing but not parser differences. Native core storage is row-oriented; do not claim a columnar aggregate variant is plain GIN PostgreSQL. [PG-limits], [PG-parser].

| today in our harness | change to | why | source |
|---|---|---|---|
| One concatenated GIN expression | Separate stored vectors and GINs for input/output | Prevent cross-field phrase matches and repeated text parsing | [PG-text], [PG-index] |
| Default TOAST compression | Explicit PGLZ/LZ4 variants | Measure actual space/read tradeoff | [PG-toast], [PG-memory] |
| No substring index | `pg_trgm` on required raw fields | Exact LIKE acceleration with recheck | [PG-trgm] |
| No long-position qualification | Detect limits and use exact fallback or mark unsupported | Avoid accepting incomplete phrase matches | [PG-limits] |
| COPY then maintenance | Keep; record GIN pending-list and WAL state | Suitable bulk path already present | [PG-load], [PG-gin] |

## Tantivy baseline library (including tantivy-deep)

Local evidence: [baseline code](../../bench/tantivy/src/main.rs), [pin](../../bench/tantivy/Cargo.toml), [launcher](../../bench/tantivy/run.sh), [deep probes](../../bench/tantivy-deep/src/main.rs), [deep pin](../../bench/tantivy-deep/Cargo.toml).

1. **Version.** Both pins: `0.27.0`. docs.rs `latest` resolves to 0.27.0. GitHub's latest-release link lagged at 0.26.1 when read; do not downgrade based on that metadata. Use the published crate and lockfile. No newer stable crate was found. [TV-release], [TV-gh].
2. **Disk.** Today's `TEXT|STORED` keeps positions and field norms, with default LZ4 and 16,384-byte stored-document blocks. Test ZSTD and larger blocks using `IndexSettings.docstore_compression`/`docstore_blocksize`; the compression level is configurable when the feature is built. Set field norms false for count/time-ordered queries. Keep raw text stored; fast columns serve aggregates, not raw reconstruction. [TV-settings], [TV-compressor], [TV-schema]. Larger blocks can require more decompression for one retrieved document (my reading of the block reader). Compare both Q4 and size. Wait for merges, garbage collect obsolete segments, and sum all referenced index components plus metadata. Current merged and unmerged variants must remain separately labeled. [TV-store], [TV-writer].
3. **Words/phrases.** Keep `WithFreqsAndPositions`, separate input/output fields and zero-slop `PhraseQuery`. Explicit SimpleTokenizer + LowerCaser, no stemming/stop words. Default analyzer removes long tokens; configure the boundary/length policy and verify Unicode behavior. Do not confuse `Basic` postings with phrase support. Field norms are unnecessary when scores are not requested. [TV-tokenizer], [TV-schema], [TV-phrase].
4. **Q12.** RegexQuery over terms (`.*escaped_fragment.*`) can implement inside-word matching by dictionary enumeration. It is not arbitrary raw substring search across separators. A separate NgramTokenizer field is possible, with exact candidate verification and charged disk/build cost. No workload-optimal n-gram or dictionary layout was found. [TV-regex], [TV-ngram].
5. **Aggregates/traces.** Keep numeric fast fields and raw fast dimensions; use score-free collectors for counts and time TopDocs. The baseline's custom distinct-trace collectors are part of its implementation and must be timed. Whole-trace/session summaries, exact integer rank and cost logic require application/library code, not merely schema options. Native approximate percentile aggregation is not automatically the exact extra-query contract. [TV-collectors], [TV-aggs], local collectors.
6. **Load.** Current writer has 1 GiB split across up to eight threads and commits every 64 MiB of raw input. For a bulk snapshot, let memory-driven segment flushes work and commit at the declared durability boundary; compare a final bulk commit separately from live 64 MiB commits. Include merge completion. Indexing threads divide the writer memory; more threads with the same budget can create more small segments. Commit sync behavior is separate from any application WAL acknowledgment. [TV-writer], local ingest.
7. **Caches.** A built-in whole-answer cache was not found in the public searcher/collector APIs. Stored-block readers and mmap/OS pages are data caches. Keep them warm under the common protocol. `tantivy-deep`'s alternative dictionary/IO probes are separate experiments, not a second database. [TV-store], [TV-collectors], local deep code.
8. **Memory.** Writer budget is not a process ceiling: merges, readers, collectors, stored-block decompression and mmap pages also consume memory. Set threads and writer memory explicitly under the shared total; use the library's per-thread minimum rather than allocating tiny heaps to many workers. A measured sufficient total for these data: not found. [TV-writer].
9. **Unequal parts.** Tantivy is a library; trace joins, upsert identity, summaries and exact aggregates must be implemented. Native versus server transport overhead cannot be equalized by an index option. The optional sstable dictionary experiment in `tantivy-deep` must not silently replace the baseline's dictionary. [TV-release], local deep code.

| today in our harness | change to | why | source |
|---|---|---|---|
| LZ4/16 KiB stored blocks | Explicit ZSTD/block-size candidates | Give the library a documented compression option | [TV-settings], [TV-compressor] |
| `TEXT` norms plus positions | Norms off, positions on | Counts/chronological lists do not need relevance norms | [TV-schema] |
| Frequent bulk commits, up to eight threads | Explicit bulk/live variants and total memory accounting | Segment count and flush policy change load/read cost | [TV-writer] |
| Merged/unmerged/deep probes | Keep distinct labels and complete file totals | Do not combine different storage layouts | Local launchers, [TV-writer] |

## Additional harness: Mastra DuckDB public API

Local evidence: [API-only harness](../../bench/mastra-duckdb/run.mjs), [launcher](../../bench/mastra-duckdb/run.sh). No private code was consulted.

1. **Version.** No package/revision pin: it imports a built external checkout from `MASTRA_REPO`. Current stable version of that exact imported checkout: **not found**. Record its public commit/package versions and linked DuckDB version. A moving checkout cannot serve as a reproducible pin.
2. **Disk.** Counts `.duckdb` plus WAL after close. Use DuckDB's rules above and include its event/metric tables, not just reconstructed spans. The public API's own compression tuning surface was not established.
3. **Words/phrases.** The harness declares Q1/Q2/Q3/Q8 unsupported through the API used. Do not turn this into “DuckDB cannot search text”; the direct SQL/FTS harness is separate.
4. **Q12.** Not implemented; a public prompt/output substring method sufficient for it was not established.
5. **Aggregates/traces.** Q6 uses metric timestamps equal to span end, while SPEC filters by start. It checks a separately computed truth; even accidental equality on a dataset does not make the semantics equal. Q7 uses two independent `spans.some` predicates and a 31-day API window. Preserve this as a product-API comparison with its own limits.
6. **Load.** It sends start/metric/end events through the exporter, using its batch size of 1,000 events, then shutdown/close. This does more work than loading one raw span row. Lower-level COPY would change what this baseline measures.
7. **Caches.** No complete-answer cache control was found in the harness. DuckDB core rules above do not prove the external product layer is cache-free.
8. **Memory.** Harness comments state 2 GB default and threads equal to cores; these are not proof of the current imported checkout. Record effective settings and include exporter/event buffers.
9. **Unequal parts.** API semantics, 31-day window, metric-time Q6 and unsupported text operations cannot be fixed by a codec. Keep outside the main same-query engine table. All findings in this section are static readings of the linked local harness, not current vendor guarantees.

| today in our harness | change to | why | source |
|---|---|---|---|
| External checkout without pin | Record exact public commit and packages | Reproducibility | Local harness |
| Q6 uses its own end-time truth | Separate result, explicitly different query | It is not SPEC Q6 | Local Q6 |
| API/event baseline alongside engines | Separate product-API table | Extra ingest work and API gaps differ from engine settings | Local harness, [DU-fts] |

## Small trace stores: feasibility, not benchmark results

None has a harness or pin in this checkout. These are shorter eligibility checks. No complete Q1–Q23 implementation or successful run was established for any of them. Source versions below are separate from a release label: a default-branch README may describe work after a release.

### NightsWatchDB

**Version:** stable release not found; default-branch docs describe completed checkpoint 7. **Candidate for part of the benchmark**, via OTLP ingest and HTTP trace/list/token/search APIs. Search covers flushed pieces; docs exclude buffered text and values too short to become pieces. Its index stores no positions: phrases are verified against a single piece. Preserve input/output mapping, flush before checks, disable retention over the corpus, and include WAL, manifests, pieces and indexes in size. Exact full-span phrase coverage, Q12, exact percentiles and every extra update/score rule remain unestablished. [NW-repo], [NW-checkpoints].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Prototype only after a complete text-coverage/count check | A fast search over only some text is not Q1/Q3 | [NW-checkpoints] |

### IMBH

**Version:** latest release found `v0.9.0`, pre-1.0 library. **Candidate through Rust OTLP ingestion and DataFusion SQL**, with typed trace retrieval. Pinned tokenizer code lowercases, splits non-alphanumeric characters, and has no stemming/stop words. Pinned index keeps frequencies but no positions; `matches` is token AND, not phrase order. Q3 therefore needs an engine-side exact recheck or unsupported status. SQL is the plausible route for Q6/Q7, substring scans and extra aggregates; exact queries were not tested. Point update/delete is not part of its stated scope. Flush/maintain/close, count Parquet/index/WAL, and verify the configured sync policy. [IM-release], [IM-repo], [IM-text], [IM-index].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Rust/SQL adapter with explicit phrase and mutation gaps | Token containment is not an exact phrase | [IM-text], [IM-index] |

### Zenith

**Version:** release found `v0.0.1`; default-branch README calls the product alpha. **Candidate for a base-query adapter**, using HTTP/OTLP ingestion and SQL. Its public FTS source parses phrase syntax and contains a phrase test; this is code evidence, not a passed test here. SQL/trace retrieval make Q4/Q6 plausible; exact two-span Q7, Q12 and nearest-rank extras remain unverified. The local quickstart's in-memory catalog is not proof of durable recovery. Count its object-store segments/WAL and durable catalog, plus retained text indexes; declare local versus object-store placement. [ZE-release], [ZE-repo], [ZE-fts].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Pin alpha revision; verify SQL/counts, full text and catalog recovery before timing | Advertised SQL and a phrase test do not prove all benchmark shapes | [ZE-repo], [ZE-fts] |

### WispTraceDB

**Version:** stable release not found; reviewed default branch is an early Go library. **Candidate for trace retrieval and model/token/cost subsets**, via `IngestBatch`/OTLP JSON, `Trace`, `Query`, `Costs` and `TokensByModel`. Docs say writes are durable before return and `Sync` waits for read visibility. Extend the default seven-day retention before historical ingest. Indexed prompt/output word/phrase search, exact percentiles and a two-independent-span predicate were not found. Adding another FTS engine would be a combined product, not a native WispTraceDB result. Count segments, Pebble state and WAL. [WI-repo], [WI-query].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Subset adapter; mark text queries not established | No documented native indexed phrase path was found | [WI-repo], [WI-query] |

### Farfield

**Version:** `v0.1.0-alpha.1` pre-release found; reviewed default branch also describes later development. **Candidate for ingestion, hydrated trace/history reads and search subsets.** Its README documents OTLP HTTP, content-addressed payloads, quoted phrases and indexed filters. An exact count rather than ranked top-K must be established. General grouped token sums, two-span joins, arbitrary substring search and all mutation/score checks were not found in this pass. Count authoritative object history/blobs and rebuildable search projections separately and together; index rebuild/flush belongs inside load completion. [FA-release], [FA-repo].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Verify exact counts and query coverage before a subset adapter | Search and durable history alone do not establish Q6/Q7 | [FA-repo] |

### Pitot

**Version:** latest release-list entry found `v2026.11.14-alpha`; no stable GA found. The generic latest-release redirect returned an older alpha, so use the full release list and an exact tag. **Candidate through OTLP ingest and its typed query/PitotQL layer**, backed by local Parquet and DuckDB. Exact field mapping, positional text index, complete Q7, integer percentile rules and replacement APIs remain unestablished. Plain substring/SQL scans may be possible but need checked engine-side queries. Disable retention over the source range; count Parquet, control SQLite and required state. Include batch persistence and query visibility, not only OTLP acceptance. [PI-release], [PI-repo].

| today in our harness | change to | why | source |
|---|---|---|---|
| Absent | Pin alpha; establish all query semantics before timing | DuckDB underneath does not prove exposed API equivalence | [PI-repo], [PI-release] |

## Remaining implementation gates

No setting above is a measured improvement. Before the later re-run, resolve the explicitly open cache-disable controls, analyzer semantics, exact percentile paths and durability guarantees. Save effective DDL/configuration, engine plans, cache counters, rejected-row counts and size manifests alongside results. A failed or unavailable query gets **FAIL** or **not supported**, not a latency. No harness code or other repository file was changed by this research.

## Sources

All sources below were read on **2026-12-01**. Links are public, first-party documentation, release notes or source. Local links above refer to the checkout commit named at the start. A rolling documentation version is a research scope, not a claim that every feature is present in our old pin. Raw source links are used where the rendered documentation could not be read.

- **ClickHouse and chDB.** ClickHouse rolling 26.11 documentation; release list establishes 26.11.6.4. chDB release 4.5.1; repository README is a default-branch snapshot. Read: 2026-12-01. [CH-release]; [CH-26.11]; [CH-text]; [CH-compression]; [CH-types]; [CH-projections]; [CH-quantile]; [CH-insert]; [CH-optimize]; [CH-parts]; [CH-cache]; [CH-condition]; [CH-merge-settings]; [CH-durability]; [CH-memory]; [CH-replacing]; [CHDB-release]; [CHDB-repo].
- **Quickwit.** Release 0.9.3; stable documentation banner 0.9.0. Main-branch SQL work is not a shipping-binary guarantee. Read: 2026-12-01. [QW-release]; [QW-index]; [QW-node]; [QW-query]; [QW-api]; [QW-delete]; [QW-cli]; [QW-aggs].
- **OpenObserve.** Release and configuration source v1.2.0; website documentation is rolling. Read: 2026-12-01. [OO-release]; [OO-text]; [OO-env]; [OO-config]; [OO-stream]; [OO-index].
- **ParadeDB.** Release 0.27.1; rolling docs reviewed against that release. The bitmap page explicitly dates its behavior to 0.26.2. Underlying PostgreSQL is a separate version. Read: 2026-12-01. [PD-release]; [PD-create]; [PD-columnar]; [PD-reads]; [PD-config]; [PD-bitmap]; [PD-simple]; [PD-ngram]; [PD-term]; [PD-phrase]; [PD-regex]; [PD-filters]; [PD-aggs]; [PD-percentiles]; [PD-guarantees].
- **Elasticsearch.** Release v9.5.7; rolling Elastic reference docs. ES-aggs is explicitly historical 8.19 evidence, used only to identify a precision check for 9.5.7. Read: 2026-12-01. [ES-release]; [ES-disk]; [ES-load]; [ES-settings]; [ES-text]; [ES-wildcard]; [ES-query-cache]; [ES-request-cache]; [ES-columnar]; [ES-source]; [ES-sort]; [ES-merge]; [ES-stats]; [ES-pattern]; [ES-composite]; [ES-percentiles]; [ES-translog]; [ES-heap]; [ES-aggs].
- **OpenSearch.** Release 3.10.1; latest rolling docs. Codec page documents the version gates for ZSTD; the wildcard field dates from 2.15. Read: 2026-12-01. [OS-release]; [OS-codecs]; [OS-maintenance]; [OS-settings]; [OS-analyzers]; [OS-phrase]; [OS-wildcard]; [OS-aggregations]; [OS-percentiles]; [OS-percentiles-bucket]; [OS-bulk]; [OS-cache]; [OS-memory].
- **DuckDB.** Release 2.0.1 and versioned 2.0 LTS docs; DU-fts15 is the older 1.5 documentation for the harness generation. Read: 2026-12-01. [DU-release]; [DU-fts]; [DU-fts15]; [DU-config]; [DU-index]; [DU-memory]; [DU-checkpoint]; [DU-text]; [DU-aggregates]; [DU-load].
- **SQLite.** Release history identifies 3.54.1; rolling FTS5/SQL/PRAGMA docs. Node's actual linked version and build options remain unverified. Read: 2026-12-01. [SQ-release]; [SQ-fts]; [SQ-pragma]; [SQ-vacuum]; [SQ-window]; [SQ-percentile]; [SQ-transactions]; [SQ-wal].
- **LanceDB.** Release list identifies 0.42.1. Embedded documentation path v0-41-0; the pages explicitly flag newer client requirements and Enterprise-only SQL. File-format article concerns Lance 2.2, not a proven Node 0.41 default. Read: 2026-12-01. [LA-release]; [LA-versions]; [LA-format]; [LA-fts-index]; [LA-search]; [LA-guarantees]; [LA-compact]; [LA-scalar]; [LA-sql]; [LA-ingest].
- **GreptimeDB.** Release 1.3.2; 1.3 beta/1.3.1 release notes and pinned 1.3.1 config. Website user docs are rolling; the contributor WAL page still carried a 1.2 scope, cross-checked with pinned config. Read: 2026-12-01. [GT-release]; [GT-1.3]; [GT-1.3.1]; [GT-index]; [GT-config]; [GT-create]; [GT-persistence]; [GT-ssts]; [GT-index-meta]; [GT-design]; [GT-copy]; [GT-wal]; [GT-explain]; [GT-analyzer-source].
- **Apache Doris.** Release 4.1.5, pinned 4.1.5-release BE source, and versioned 4.x docs. No dev-only option is treated as proven in 4.1.5. Read: 2026-12-01. [DO-release]; [DO-index]; [DO-analyzer]; [DO-compression]; [DO-ngram]; [DO-cache]; [DO-condition]; [DO-sql-cache]; [DO-log]; [DO-be-source]; [DO-scoring]; [DO-model]; [DO-load]; [DO-percentile]; [DO-mv].
- **PostgreSQL.** Versioned PostgreSQL 18 docs for the 18.7 pin; release index and 19.0 release notes for the upgrade comparison. Read: 2026-12-01. [PG-release]; [PG-19]; [PG-toast]; [PG-memory]; [PG-text]; [PG-index]; [PG-limits]; [PG-trgm]; [PG-load]; [PG-size]; [PG-vacuum]; [PG-gin]; [PG-wal]; [PG-prepare]; [PG-parser]; [PG-dictionaries]; [PG-aggregates]; [PG-brin].
- **Tantivy.** Published crate and tagged source 0.27.0. TV-gh is the lagging GitHub latest-release metadata, not the crate-version authority. Read: 2026-12-01. [TV-release]; [TV-gh]; [TV-settings]; [TV-compressor]; [TV-tokenizer]; [TV-schema]; [TV-store]; [TV-writer]; [TV-phrase]; [TV-regex]; [TV-ngram]; [TV-collectors]; [TV-aggs].
- **Small trace stores.** NightsWatchDB, WispTraceDB and repository README/code links without tags: default-branch snapshots on the read date, stable version not established. IMBH source is pinned v0.9.0. Zenith release v0.0.1, Farfield v0.1.0-alpha.1, Pitot v2026.11.14-alpha; their main branches may differ. Read: 2026-12-01. [NW-repo]; [NW-checkpoints]; [IM-release]; [IM-repo]; [IM-text]; [IM-index]; [ZE-release]; [ZE-repo]; [ZE-fts]; [WI-repo]; [WI-query]; [FA-release]; [FA-repo]; [PI-release]; [PI-repo].

[CH-release]: https://github.com/ClickHouse/ClickHouse/releases
[CH-26.11]: https://presentations.clickhouse.com/2026-release-26.11/
[CH-text]: https://clickhouse.com/docs/reference/engines/table-engines/mergetree-family/textindexes
[CH-compression]: https://clickhouse.com/docs/guides/clickhouse/data-modelling/compression/compression-in-clickhouse
[CH-types]: https://clickhouse.com/docs/concepts/best-practices/select-data-type
[CH-projections]: https://clickhouse.com/docs/concepts/features/projections/projections
[CH-quantile]: https://clickhouse.com/docs/reference/functions/aggregate-functions/quantileExact
[CH-insert]: https://clickhouse.com/docs/concepts/best-practices/selecting-an-insert-strategy
[CH-optimize]: https://clickhouse.com/docs/concepts/best-practices/avoid-optimize-final
[CH-parts]: https://clickhouse.com/docs/reference/system-tables/parts
[CH-cache]: https://clickhouse.com/docs/concepts/features/performance/caches/query-cache
[CH-condition]: https://clickhouse.com/blog/introducing-the-clickhouse-query-condition-cache
[CH-merge-settings]: https://clickhouse.com/docs/reference/settings/merge-tree-settings
[CH-durability]: https://clickhouse.com/blog/update-performance-clickhouse-vs-postgresql
[CH-memory]: https://clickhouse.com/docs/reference/settings/session-settings/max-bytes
[CH-replacing]: https://clickhouse.com/docs/concepts/features/operations/update/replacing-merge-tree
[CHDB-release]: https://github.com/chdb-io/chdb/releases
[CHDB-repo]: https://github.com/chdb-io/chdb
[QW-release]: https://github.com/quickwit-oss/quickwit/releases
[QW-index]: https://quickwit.io/docs/configuration/index-config
[QW-node]: https://quickwit.io/docs/configuration/node-config
[QW-query]: https://quickwit.io/docs/reference/query-language
[QW-api]: https://quickwit.io/docs/reference/es_compatible_api
[QW-delete]: https://quickwit.io/docs/reference/rest-api
[QW-cli]: https://quickwit.io/docs/reference/cli
[QW-aggs]: https://quickwit.io/docs/reference/aggregation
[OO-release]: https://github.com/openobserve/openobserve/releases/tag/v1.2.0
[OO-text]: https://openobserve.ai/docs/reference/sql-functions/full-text-search/
[OO-env]: https://openobserve.ai/docs/administration/configuration/environment-variables/
[OO-config]: https://raw.githubusercontent.com/openobserve/openobserve/v1.2.0/src/config/src/config.rs
[OO-stream]: https://openobserve.ai/docs/reference/api/stream/setting/
[PD-release]: https://github.com/paradedb/paradedb/releases
[PD-create]: https://www.paradedb.com/docs/reference/indexing/create-index.md
[PD-columnar]: https://www.paradedb.com/docs/reference/indexing/columnar.md
[PD-reads]: https://www.paradedb.com/docs/operate/performance-tuning/reads
[PD-config]: https://www.paradedb.com/docs/reference/configuration.md
[PD-bitmap]: https://www.paradedb.com/docs/reference/indexing/bitmap-postings.md
[PD-simple]: https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/simple.md
[PD-ngram]: https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/ngrams.md
[PD-term]: https://www.paradedb.com/docs/reference/full-text/term.md
[PD-phrase]: https://www.paradedb.com/docs/reference/full-text/phrase.md
[PD-regex]: https://www.paradedb.com/docs/reference/full-text/regex.md
[PD-filters]: https://www.paradedb.com/docs/reference/token-filters/overview.md
[PD-aggs]: https://www.paradedb.com/docs/reference/aggregates/overview.md
[PD-percentiles]: https://www.paradedb.com/docs/reference/aggregates/metrics/percentiles.md
[PD-guarantees]: https://www.paradedb.com/docs/concepts/guarantees.md
[ES-release]: https://github.com/elastic/elasticsearch/releases/tag/v9.5.7
[ES-disk]: https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/disk-usage
[ES-load]: https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/indexing-speed
[ES-settings]: https://www.elastic.co/docs/reference/elasticsearch/index-settings/index-modules
[ES-text]: https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/text
[ES-wildcard]: https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/keyword
[ES-query-cache]: https://www.elastic.co/docs/reference/elasticsearch/configuration-reference/node-query-cache-settings
[ES-request-cache]: https://www.elastic.co/docs/reference/elasticsearch/rest-apis/shard-request-cache
[ES-columnar]: https://www.elastic.co/docs/reference/elasticsearch/columnar
[ES-source]: https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/mapping-source-field
[ES-sort]: https://www.elastic.co/docs/reference/elasticsearch/index-settings/sorting
[ES-merge]: https://www.elastic.co/docs/api/elasticsearch/operation/operation-indices-forcemerge
[ES-stats]: https://www.elastic.co/docs/api/elasticsearch/operation/operation-indices-stats
[ES-pattern]: https://www.elastic.co/docs/reference/text-analysis/analysis-pattern-tokenizer
[ES-composite]: https://www.elastic.co/docs/reference/aggregations/search-aggregations-bucket-composite-aggregation
[ES-percentiles]: https://www.elastic.co/docs/reference/aggregations/search-aggregations-metrics-percentile-aggregation
[ES-translog]: https://www.elastic.co/docs/reference/elasticsearch/index-settings/translog
[ES-heap]: https://www.elastic.co/docs/reference/elasticsearch/jvm-settings
[ES-aggs]: https://www.elastic.co/guide/en/elasticsearch/reference/8.19/search-aggregations.html
[OS-release]: https://github.com/opensearch-project/OpenSearch/releases/tag/3.10.1
[OS-codecs]: https://docs.opensearch.org/latest/im-plugin/index-codecs/
[OS-maintenance]: https://docs.opensearch.org/latest/im-plugin/index-maintenance/
[OS-settings]: https://docs.opensearch.org/latest/install-and-configure/configuring-opensearch/index-settings/
[OS-analyzers]: https://docs.opensearch.org/latest/analyzers/custom-analyzer/
[OS-phrase]: https://docs.opensearch.org/latest/query-dsl/full-text/match-phrase/
[OS-wildcard]: https://docs.opensearch.org/latest/mappings/supported-field-types/wildcard/
[OS-aggregations]: https://docs.opensearch.org/latest/aggregations/
[OS-percentiles]: https://docs.opensearch.org/latest/aggregations/metric/percentile/
[OS-percentiles-bucket]: https://docs.opensearch.org/latest/aggregations/pipeline/percentiles-bucket/
[OS-bulk]: https://docs.opensearch.org/latest/api-reference/document-apis/bulk/
[OS-cache]: https://docs.opensearch.org/latest/search-plugins/caching/request-cache/
[OS-memory]: https://docs.opensearch.org/latest/install-and-configure/install-opensearch/index/
[DU-release]: https://github.com/duckdb/duckdb/releases/tag/v2.0.1
[DU-fts]: https://duckdb.org/docs/2.0/core_extensions/full_text_search
[DU-fts15]: https://duckdb.org/docs/1.5/core_extensions/full_text_search
[DU-config]: https://duckdb.org/docs/2.0/configuration/overview
[DU-index]: https://duckdb.org/docs/2.0/guides/performance/indexing
[DU-memory]: https://duckdb.org/docs/2.0/guides/performance/how_to_tune_workloads
[DU-checkpoint]: https://duckdb.org/docs/2.0/sql/statements/checkpoint
[DU-text]: https://duckdb.org/docs/2.0/sql/functions/text
[DU-aggregates]: https://duckdb.org/docs/2.0/sql/functions/aggregates
[DU-load]: https://duckdb.org/docs/2.0/data/overview
[SQ-release]: https://sqlite.org/changes.html
[SQ-fts]: https://sqlite.org/fts5.html
[SQ-pragma]: https://sqlite.org/pragma.html
[SQ-vacuum]: https://sqlite.org/lang_vacuum.html
[SQ-window]: https://sqlite.org/windowfunctions.html
[SQ-percentile]: https://sqlite.org/percentile.html
[SQ-transactions]: https://sqlite.org/lang_transaction.html
[SQ-wal]: https://sqlite.org/wal.html
[LA-release]: https://github.com/lancedb/lancedb/releases
[LA-versions]: https://docs.lancedb.com/llms.txt
[LA-format]: https://www.lancedb.com/blog/lance-file-format-2-2-taming-complex-data
[LA-fts-index]: https://docs.lancedb.com/oss/v0-41-0/indexing/fts-index.md
[LA-search]: https://docs.lancedb.com/oss/v0-41-0/search/full-text-search.md
[LA-guarantees]: https://docs.lancedb.com/oss/v0-41-0/basics/guarantees.md
[LA-compact]: https://docs.lancedb.com/oss/v0-41-0/maintenance/compaction.md
[LA-scalar]: https://docs.lancedb.com/oss/v0-41-0/indexing/scalar-index.md
[LA-sql]: https://docs.lancedb.com/oss/v0-41-0/basics/sql.md
[LA-ingest]: https://docs.lancedb.com/oss/v0-41-0/ingestion/insert.md
[GT-release]: https://github.com/GreptimeTeam/greptimedb/releases/tag/v1.3.2
[GT-1.3]: https://docs.greptime.com/release-notes/release-1-3-0-beta-2/
[GT-1.3.1]: https://docs.greptime.com/release-notes/release-1-3-1/
[GT-index]: https://docs.greptime.com/user-guide/manage-data/data-index/
[GT-config]: https://raw.githubusercontent.com/GreptimeTeam/greptimedb/v1.3.1/config/datanode.example.toml
[GT-create]: https://docs.greptime.com/reference/sql/create/
[GT-persistence]: https://docs.greptime.com/contributor-guide/datanode/data-persistence-indexing/
[GT-ssts]: https://docs.greptime.com/reference/sql/information-schema/ssts-manifest/
[GT-index-meta]: https://docs.greptime.com/reference/sql/information-schema/ssts-index-meta/
[GT-design]: https://docs.greptime.com/user-guide/deployments-administration/performance-tuning/design-table/
[GT-copy]: https://docs.greptime.com/reference/sql/copy/
[GT-wal]: https://docs.greptime.com/contributor-guide/datanode/wal/
[GT-explain]: https://docs.greptime.com/reference/sql/explain/
[DO-release]: https://doris.apache.org/releases/v4.1/release-4.1.5/
[DO-index]: https://doris.apache.org/docs/4.x/table-design/index/inverted-index/overview/
[DO-analyzer]: https://doris.apache.org/docs/4.x/table-design/index/inverted-index/custom-analyzer/
[DO-compression]: https://doris.apache.org/docs/4.x/table-design/column-compression/
[DO-ngram]: https://doris.apache.org/docs/4.x/table-design/index/ngram-bloomfilter-index/
[DO-cache]: https://doris.apache.org/docs/4.x/query-acceleration/query-cache/
[DO-condition]: https://doris.apache.org/docs/4.x/query-acceleration/condition-cache/
[DO-sql-cache]: https://doris.apache.org/docs/4.x/query-acceleration/sql-cache-manual/
[DO-log]: https://doris.apache.org/docs/4.x/observability/log/
[DO-be-source]: https://raw.githubusercontent.com/apache/doris/4.1.5-release/be/src/common/config.cpp
[DO-scoring]: https://doris.apache.org/docs/4.x/table-design/index/inverted-index/scoring/
[DO-model]: https://doris.apache.org/docs/4.x/table-design/data-model/unique/
[DO-load]: https://doris.apache.org/docs/4.x/data-operate/import/import-way/stream-load-manual/
[DO-percentile]: https://doris.apache.org/docs/4.x/sql-manual/sql-functions/aggregate-functions/percentile/
[DO-mv]: https://doris.apache.org/docs/4.x/query-acceleration/materialized-view/overview/
[PG-release]: https://www.postgresql.org/docs/release/
[PG-19]: https://www.postgresql.org/docs/19/release-19.html
[PG-toast]: https://www.postgresql.org/docs/18/storage-toast.html
[PG-memory]: https://www.postgresql.org/docs/18/runtime-config-resource.html
[PG-text]: https://www.postgresql.org/docs/18/textsearch-controls.html
[PG-index]: https://www.postgresql.org/docs/18/textsearch-indexes.html
[PG-limits]: https://www.postgresql.org/docs/18/textsearch-limitations.html
[PG-trgm]: https://www.postgresql.org/docs/18/pgtrgm.html
[PG-load]: https://www.postgresql.org/docs/18/populate.html
[PG-size]: https://www.postgresql.org/docs/18/functions-admin.html
[PG-vacuum]: https://www.postgresql.org/docs/18/routine-vacuuming.html
[PG-gin]: https://www.postgresql.org/docs/18/gin.html
[PG-wal]: https://www.postgresql.org/docs/18/runtime-config-wal.html
[PG-prepare]: https://www.postgresql.org/docs/18/sql-prepare.html
[PG-parser]: https://www.postgresql.org/docs/18/textsearch-parsers.html
[PG-dictionaries]: https://www.postgresql.org/docs/18/textsearch-dictionaries.html
[PG-aggregates]: https://www.postgresql.org/docs/18/functions-aggregate.html
[PG-brin]: https://www.postgresql.org/docs/18/brin.html
[TV-release]: https://docs.rs/tantivy/latest/tantivy/
[TV-gh]: https://github.com/quickwit-oss/tantivy/releases/latest
[TV-settings]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/index/index_meta.rs
[TV-compressor]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/store/compressors.rs
[TV-tokenizer]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/tokenizer/tokenizer_manager.rs
[TV-schema]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/schema/text_options.rs
[TV-store]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/store/reader.rs
[TV-writer]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/indexer/index_writer.rs
[TV-phrase]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/query/phrase_query/phrase_query.rs
[TV-regex]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/query/regex_query.rs
[TV-ngram]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/tokenizer/ngram_tokenizer.rs
[TV-collectors]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/collector/mod.rs
[TV-aggs]: https://raw.githubusercontent.com/quickwit-oss/tantivy/0.27.0/src/aggregation/mod.rs
[NW-repo]: https://github.com/eKuG/NightsWatchDB
[NW-checkpoints]: https://raw.githubusercontent.com/eKuG/NightsWatchDB/main/docs/CHECKPOINTS.md
[IM-release]: https://github.com/moriyoshi/imbh/releases/tag/v0.9.0
[IM-repo]: https://raw.githubusercontent.com/moriyoshi/imbh/v0.9.0/README.md
[IM-text]: https://raw.githubusercontent.com/moriyoshi/imbh/v0.9.0/crates/imbh-core/src/text.rs
[IM-index]: https://raw.githubusercontent.com/moriyoshi/imbh/v0.9.0/crates/imbh-index/src/lib.rs
[ZE-release]: https://github.com/Polarityinc/zenith/releases
[ZE-repo]: https://github.com/Polarityinc/zenith
[ZE-fts]: https://raw.githubusercontent.com/Polarityinc/zenith/main/crates/zen_fts/src/query.rs
[WI-repo]: https://github.com/GuhaneshT/WispTraceDB
[WI-query]: https://raw.githubusercontent.com/GuhaneshT/WispTraceDB/main/query.go
[FA-release]: https://github.com/Farfield-Dev/farfield/releases
[FA-repo]: https://github.com/Farfield-Dev/farfield
[PI-release]: https://github.com/labstack/pitot/releases
[PI-repo]: https://github.com/labstack/pitot

[OO-index]: https://openobserve.ai/docs/user-guide/advanced/query-tuning/tantivy-index/
[GT-analyzer-source]: https://raw.githubusercontent.com/GreptimeTeam/greptimedb/v1.3.1/src/index/src/fulltext_index.rs
