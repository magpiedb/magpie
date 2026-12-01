# Plan

The engine plan. For the product (users, parts, repos, milestones and their order), see [PRODUCT.md](PRODUCT.md). PRODUCT.md section 10 sets the order of the steps below.

What we build, in what order, and what we do not build. Each decision points to a finding in [FINDINGS.md](FINDINGS.md) (F1 to F13) or an open question (O1 to O7).

## Goal

**Magpie: an embedded store for AI-agent traces.** A library you add to your app, like SQLite. An optional server (`magpie-server`, PRODUCT.md section 5) uses the same engine for many writers.

It must do three things in one engine:

1. Full-text search over prompts and responses in milliseconds, at any data size.
2. Fetch a whole trace, and filter and sum over traces, in milliseconds.
3. Keep its data as immutable files that can live on object storage.

No open-source tool we tested does all three. We tested 15 (F5, F6, F13, F14).

**Who it is for:** anyone who stores agent traces and does not want to run ClickHouse. It takes standard OpenTelemetry spans, so it is not tied to one framework.

**Not the goal:** to match Braintrust's scale. They run many machines for many customers. Magpie is one process, sized for one team or one product. The file layout must not block growth later (see "Scale path").

## Foundation decisions

| # | Decision | Why | Finding |
|---|---|---|---|
| D1 | Build on the `tantivy` crate. Do not write an index. | Fastest on all 8 queries on big spans. One crate gives text index, columns and document store. | F2, F3 |
| D2 | One engine. No DuckDB or ClickHouse beside it. | Tantivy sums are level with DuckDB for normal group counts and far faster when a text filter is in the query. | F4, F8 |
| D3 | Store derived numbers at write time (total tokens, cost, has-error). | Tantivy cannot order by a sum of two fields. A precomputed column made the query 11x faster. | F8 |
| D4 | One index writer thread per store. | Keeps the spans of a trace together: smaller disk, faster trace queries, and faster bulk load in our test. | F4 |
| D4b | The number of writer threads is an option (default 1). | One thread keeps a trace's spans together in bulk loads. 8 threads wrote 158 MB/s in the scale test. Trace queries read summaries (D13), so they no longer depend on span order. | F16 |
| D5 | Commit on a timer (default 500 ms). No "merge the log into reads" path. | A commit takes 44 to 113 ms. New data is searchable in 150 to 600 ms. That is fresh enough. | F7 |
| D6 | A write log, for durability only. | A commit every 500 ms means a crash can lose 500 ms of spans. The log closes that gap. It is replayed on start. | F7 |
| D7 | Object storage is the durable home. Local disk is the cache that queries read. | A cold query needs 24 to 64 separate reads. That is fine on local disk and slow over a network. | F10 |
| D8 | ~~`sstable` term dictionary from day one.~~ **Reversed (F16): the default FST dictionary.** | `sstable` made warm text queries 10 to 20x slower and id lookups (span replace) 2x slower. Its gain was range reads from object storage, and D7 says queries read a local cache. | F10, F15, F16 |
| D9 | Keep segment count low. Merging is a required background job. | 25 reads to open each segment. | F10 |
| D10 | A byte limit on spans in flight at ingest. | 50 MB spans pushed memory to 1.2 GB, and the writer's own budget did not stop it. | F9 |
| D11 | Rust core, bindings on top (`napi-rs` for Node first, `pyo3` for Python later). | Tantivy is Rust. Agent code is TypeScript and Python. | |
| D12 | The benchmark in `bench/` is the project's test. Every change keeps the 8 checks correct. | It already caught two wrong-but-fast results in our own code. | F1 |
| D13 | The writer keeps one summary document per trace, in the same commit as the spans, and remembers the spans of open traces in memory. | Trace queries read one document per trace: the cross-span query went from 24 ms to 1 ms. With the memory of open traces, a commit under 15,000 span updates/s takes 177 ms. | F16 |
| D14 | A span can be replaced (`upsert` = delete + add). `write` stays append-only and does not look for an old version. | Spans are written at start and at end. Append-only spans (most OTel traffic) must not pay for the lookup. | F16 |
| D15 | One writer thread applies writes and commits on the timer. Callers append to the write log and a bounded queue, and return. Three durability levels: None, Os, Disk (default). | No caller waits for a commit. No acknowledged write was lost in 130 `kill -9` runs. Memory is bounded by the queue limit. | F17 |
| D16 | A new index writer first uses up one operation number. | Works around a Tantivy 0.27 bug that can bring back a deleted document (first operation shares its number with the last commit). | F17 |
| D17 | A store is two indexes: spans, and `traces/` with the summaries, scores and saved sums. `traces/` commits first; its commit record lets `open` take back a commit that stopped between the two. (Changes D13: the summary is no longer in the same index as the spans, but still in the same store commit.) | A replaced summary left a deleted document in a span segment, and a merge of such a segment compresses all its text again. Heavy bulk load: 81.3 to 50.3 s from this alone. | F18 |
| D18 | Every trace has a number given by the writer, on its spans and its summary. Joins in `find_traces` compare numbers through a bit set. | Joins on id strings: 695 ms on 100 M spans (F16). | F18 |
| D19 | Saved sums: one row per (hour, kind, model), kept by the writer, exact in 128 bits. `aggregate` reads rows for whole hours and spans for the rest. | Sums over millions of spans were a scan. Only kind, model and time: other filters (text, user) stay a scan. | F18 |
| D20 | Our own folder type for both indexes (`dir.rs`): files go to disk with a plain `fsync`; the drive is flushed only where a commit needs it (before and after `meta.json`). | On macOS Tantivy's folder does about 20 full drive flushes per commit. Live commits: about 300 to 100 ms. | F18 |
| D21 | A word after a JSON escape is indexed as written and without the escape letter; attribute keys with dots are paths. | Agents send JSON text and flat OpenTelemetry keys (`gen_ai.request.model`). | F18 |
| D22 | The commit the store makes on its own (`max_queued_bytes`) counts span text plus 512 bytes per span, not the 4 KB per span that the write queue counts. | The 4 KB also covers the document, which the index takes over when a span is applied. With 4 KB, 1 KB spans committed five times too often: tiny segments, merges fell behind, and `close` waited 200 s on 100 M spans. 10 M spans: 70,000 to 104,000 spans/s. | F21 |
| D23 | Our own merge rule for both indexes (`merge.rs`): Tantivy's size levels, but each merge split into parts under a cap. Spans: twice `final_segment_bytes`. `traces/`: 1/8 of all summaries. | Tantivy's rule has no limit on the size of a merge result: one `traces/` segment held 86% of the summaries, and the trace list ran on about one thread (Q10 on 100 M spans 26 to 56 ms). | F21 |
| D24 | The JSON shape of queries and results lives in `magpiedb` (serde on the query types, plus `SearchQuery` and `AggregateQuery`). Node, the server and Python use it and keep no copies. A group key is the value, the bucket start, or `null`; `limit` left out = 50; `null` = not set. `testdata/query-examples.json` is the contract: every package runs it. | Two hand-made copies (Node, server) of about 150 lines each had already drifted: the server's group key was `{"str": "x"}`, Node's `"x"` (ANU-26). | |
| D25 | A whole write-log record (good checksum) that does not parse stops `open` with an error that names it. Only a cut or damaged record (crash) ends a log file quietly. | Before, replay stopped at such a record without a word: it and every later accepted write were lost. Since D24 `Span` and `Score` refuse unknown fields, so a renamed or removed field would do exactly that. | |
| D26 | A read-only store shows both indexes at one commit: it pins the `meta.json` of each (`Pinned`, `dir.rs`) and moves to a newer pair only when both commit payloads name the same `wal_seq` (`Follow`, `store.rs`). It waits up to 10 s for such a pair, then fails and keeps the pair it has. A store on S3 uses the same code (`Store::open_on` + `refresh`); an uploader gets the pairs from `Store::on_commit`. | Before, a read-only process reloaded each index on its own and could see summaries and saved sums of a commit whose spans it could not see yet (ANU-27). One code path for local readers and S3 readers (ANU-25). The cost: after a writer stops between its two commits, read-only opens fail until a writer opens the store (ANU-48). | F20, ANU-25, ANU-27 |
| D27 | Python package: pyo3 `abi3-py39` with maturin. JSON text crosses the boundary (`json.dumps` -> serde_json, parsed straight to the core types), with the GIL released for the parse and the call. Options are snake_case keyword arguments (own mapping, like Node). One error class, `MagpieError`. Sums stay exact above 2^53. | Against `pythonize` on 100,000 spans (a busy machine, not a result): the GIL is held half as long, it is faster end to end, there is no new dependency, and the error text is the same as in Node (ANU-33). | |
| D28 | The base benchmark data (`spans.ndjson`, `truth.json`, the scale generator's stream) never changes. New fields for new checks come in a second file (`extra.ndjson`) that a harness loads after Q1..Q8 and times apart; at scale, new truth comes from the spans already made, with no new random draws. | Every file in `results/` (15 engines) was made on today's data; a change of the data or of the base load would make them impossible to compare with new runs (ANU-47). | F23 |
| D29 | `aggregate` has duration percentiles (exact nearest rank, or `approx`: a DDSketch, at most 1% off, p0/p100 exact), an error count, and top-N (`sort` by count, a sum or a percentile; `limit`). The error count is in the saved-sum rows (schema 4); percentiles always read the spans. | Dashboards and alerts need p95 latency, errors per hour and top users by cost (F22). Exact keeps 8 bytes per ended span (10 M spans: +184 MB peak, busy machine); the sketch keeps at most about 4,500 buckets per group. An error count is a count, so it fits the rows; durations do not (ANU-41). | F22 |
| D30 | Tenants: one store per tenant, behind the router in `magpie-server` (`--tenants-dir`, header `x-magpie-tenant`, open on demand, close when idle, at most `--max-open-tenants` open). No tenant field in the core now. | No filter to forget, the same ids in two tenants stay two traces, delete and retention per folder, no core change. A shared store makes a small tenant pay for all data (6 to 47 times slower), turns off the saved sums for a filtered sum (about 130 times slower) and lets equal ids clash. The cost of A: 21 threads and 7 to 25 MB per open store; on macOS the 293rd open store failed (ANU-34). | F25 |
| D31 | Sessions are rows of their own in `traces/` (doc_type 5, schema 5), one per session id. At each commit the writer rebuilds the row of every session that a touched trace was in before or is in after: the summaries of that session in the last commit, minus the touched traces (by trace number), plus their new summaries. The commit record names the rebuilt sessions for `repair`. `find_sessions` (filter, sort, cursor pages) and `get_session`. | 10 of 11 products have a session list and 4 keep the session as its own row (F22). A rebuild stays exact when a trace moves to another session or is deleted; deltas cannot keep the start, the end, the first and the last trace exact. | F26 |
| D32 | Lists page by cursor, not by offset: `search`, `find_traces` and `find_sessions` return `nextCursor`. A cursor is a position (the sort key of the last row: time, id, id2, and how many copies of that row were returned), base64url of JSON, not a saved result. Each page is read as of its own call. Span ties sort by span id, then trace id. | Offset pages cost more the deeper they go, and Langfuse, Datadog and MLflow moved to cursors (F22). A position needs no state in the store, so it works on read-only stores and across restarts. The price: a row whose sort key changes during a walk can come twice or not at all. | F26 |
| D33 | Previews are read from the stored spans when a list asks (`previewChars`; session rows: 200 characters), not kept in a column. One rule for traces and sessions: the root span's input and output; a root with no input gives the input of the earliest span that has one, a root with no output gives the output of the span that ended last among those that have one. | A stored preview column needs a schema field with a fixed length and more disk for every span; a prototype was not faster (informal, busy machine, not kept). OpenTelemetry roots often have no text (the prompt is on a child model span), so a root-only rule would show empty rows. Ceiling: a trace where no span has the text is read whole. | F26 |
| D34 | `magpie-server` has API keys and TLS. Key file: JSON Lines, one key per line (tenant, rights `read`/`write`, SHA-256 of a 32-byte random key); read again every 2 s. The key's tenant picks the store; `x-magpie-tenant` naming another tenant is refused. `--tenants-dir` needs `--auth keys` or `--auth trusted-header`; it does not start without one. Every HTTP route is listed with its right (`ROUTES`, `auth.rs`); an unlisted route answers 500. TLS with rustls (`--tls-cert`, `--tls-key`) on both ports. | With no check, any caller could read or write any tenant by setting a header (F25). A plain hash is enough for random keys (not passwords). A listed-or-refused table means a new write route cannot open to read-only keys by mistake. rustls and ring were already in `Cargo.lock`. Not built: key expiry, rate limits on failed keys, client certificates. | F26 |
| D35 | Both indexes merge only neighbours in time (`merge.rs`). Segments are put in the order of their newest document. Lucene's level rule decides when: 8 neighbours of about one size (a level spans 4.8 times) make one segment; smaller segments between two of a level go with them. A merge never goes over the cap of D23, and a segment that a running merge holds is a wall. A finished segment is written again alone when a third of it is deleted; a small one waits for its neighbours. | Tantivy's rule groups by size only. One commit of a bulk load makes a big and a small segment next to each other in time, and each size merged with its own kind: a moment was in 1.8 to 3.1 segments (F28). With neighbours only it is in 1. Then a time filter skips segments, a list of the newest rows can stop early (D36), and old data can go as whole files (retention, ANU-37). Tried and dropped: waiting until neighbours fill the cap (up to 15 small segments at the newest end, slower at 10 M spans). The price: a time range lies in fewer, bigger segments, so a sum over a range on small data uses fewer threads (ANU-61). | F28, F29 |
| D36 | A list sorted by time (`search`, `find_traces`, `find_sessions`) visits the segments from the best time on, and stops when the rows it keeps are better than every time a segment left can hold (the time range is in the header of the segment's time column). A segment wholly before the cursor is not visited. The count of `find_traces` comes from the other segments without their columns. First round: the best segment and all that overlap it; then twice as many each round. | With D35 a list of the newest rows reads the newest segments only, however big the store is. When segments are in no time order, the first round is all segments on all threads: the old behaviour. The merge rule alone made lists slower at 100 M spans (documents inside a segment are in rising time order, so every match paid the full cost); the two changes must go together. | F29 |
| D37 | Text in scripts without spaces (Thai, Lao, Khmer, Burmese) and Korean syllables is indexed as pairs of characters that overlap; a query is split the same way. Chinese and Japanese stay one word per character. A combining mark stays in its word. Three case rules: `ß` = `ss`, `ς` = `σ`, `İ` = `i`. `SCHEMA_VERSION` 6. | No word list: 0.5 to 4 MB for each language, it needs updates, and it cuts unknown words (names, product words) wrong. Pairs and not single characters, because these scripts have few different characters: almost every text has each of them. Korean as pairs because a noun carries its particle. The cost is 5.0 to 6.6% more store size on such text; text in other scripts does not change. Known price: as words, a run can hit a text that has all its pairs in other places (ANU-62). | F30 |
| D38 | Filters are trees. `Filter` (spans) and `TraceFilter` (traces) hold filters of their own shape in `and`, `or` (an empty list matches nothing) and `not`. They are conditions like the other fields, so every older query is valid with the same answer. `TraceFilter` has a range `{min, max}` for each total of the trace (`spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`), read from the summary columns, and `root`, `anySpan`, `anyScore`. `root` is the span that the summary names. No query language as text: a saved view or an alert keeps this JSON. | 10 of 10 products have filters; most have OR, NOT, a root scope and filters on trace totals (MARKET.md). A tagged tree (each node is `and`, `or`, `not` or a leaf) would need a wrapper around every old query, and a typo would no longer name the bad field (D24). A list of `{column, operator, value}` is flat, so OR needs a second mechanism, and the types cannot check strings. | F31 |
| D39 | In a words query, a space makes two words free of each other; characters with no space between them are found together, in their order. The text is split at white space and each part is a phrase of its own. A phrase query does not change. | Text indexed as pairs of characters or one character at a time gave wrong hits as words: a run matched every text that had its pieces in other places (F30). English had the same fault for `e-mail`, an address, an id with dashes. A user who types no space means one thing. Tantivy's query parser and Lucene (`autoGeneratePhraseQueries`) have the same rule. | F32 |
| D40 | Retention is `Store::drop_before`: a commit of its own, the cutoff on a whole hour, a write-log record, and a commit record that holds only the cutoff. After a stop between the two commits, `open` finishes the drop. `Options::retention` calls it at open and every 10 minutes. | Old data goes as whole files (D35). Whole hours keep the saved sums exact. To take a drop back, the commit record would need every dropped summary and score: a big drop changes millions. | F33 |
| D41 | A segment that crosses the retention cutoff is not written again for its dead documents, if all of it gets old within 7 days. | 0 documents written again against 5.7 M on 10 M spans with one drop per day. The 7 days stop a segment that covers months (a store with little traffic) from holding dropped spans that long. | F33 |
| D42 | Each commit keeps the text bytes and the count of the last 1 to 2 million spans (in the commit payload); the merge limit comes from them. With no size known, the smallest limit. | Counted from the open, a commit with no new span used the largest limit and merged 8 finished segments: 8.3 M of 10 M spans written again. | F33 |
| D43 | `aggregate` takes a second key under a time bucket (`thenBy`: a field, a tag, an attribute path); rows get `key2`. `sort` and `limit` rank the series (one value over all buckets), not the rows. Tags group from their column; attributes from the index terms of the path, with no new column and no schema change. `Percentile.of` picks the duration, the cost or the tokens. The saved sums also answer whole-hour buckets with `thenBy` kind or model. | Dashboards need a series per value (MARKET.md). Datadog, LangSmith and Elasticsearch `terms` cut groups, not cells; a client can cut rows itself, but cannot get "the top 10, each with all days" from a row limit. A second field keeps old requests and the error messages that name the bad field (D24); a list in `groupBy` would not. A column for attributes would change the file format. The price: a path with many values is slow. | F34 |
| D44 | A trace has a light list of its spans (`trace_spans`: no text, start order, cursor pages) and a one-span call (`get_span`). The list reads columns; the parent id is not a column, so it comes from the stored span of each row of the page that has a parent. | `get_trace` of a 100,000-span trace is 247 MB of JSON and 306 MB of memory; the list in pages of 1,000 needs 6 MB (F35). A column for the parent id would change the file format: measure its disk and write cost first. | F35 |
| D45 | Export is a stream of JSON lines on one commit: one span per line in the shape that `write` takes, oldest first; a segment is opened at its earliest span and let go after its last; scores are a second call. Line ends inside text are escaped (U+0085, U+2028, U+2029), and a cost is written as the number that loads back as the same nano-dollars. | The file must load back (the round trip is the test, and it is the base of import). Memory must not grow with the store: 16 bytes per span of the open segments. A score can come long after its trace, so it cannot ride with the spans in time order. | F36 |
| D46 | A privacy delete (`Store::delete_traces`: by user, session, id list or trace filter) removes whole traces: spans, summary, scores. "Of a user" is every trace with a span of that user. It is a commit of its own; its write-log record holds what to delete, and the writer finds the traces when the delete's turn comes; its commit record holds one flag, and `open` finishes a half-done delete by removing every span whose trace has no summary. An empty filter is refused. | A trace cut in half has wrong sums and a wrong root. The log record with the selector makes a replay do the same thing in the same order (a later span of that user stays). A filter cannot be run again after the summaries are gone, but "a span with no summary" is exactly the deleted set, at the cost of one bit per trace. `{}` would delete a store by accident. | F37 |
| D47 | The bytes of deleted data leave the disk by a second call, `purge_deleted`: it commits, then writes again every segment that holds dead documents, alone, in both indexes, and waits. It does not wait for the 7 days of D41. | One purge serves many deletes, and it is the costly part: about the whole store, because one user is in almost every file (F37). A privacy delete must be able to say "the bytes are gone". | F37 |
| D48 | Search inside a word (`contains`, `prefix`) reads the term dictionary of each segment with a pattern and joins the span lists of the words that match. No n-gram field, no change of the file format. A text of several pieces may match at most 16,384 different words in one segment, else an error. | Text is 97% of the store; an n-gram field would grow it and slow writes. The dictionaries of the two text fields are 4 to 8 MB on stores of 0.5 to 0.6 GB, so a walk reads little. ClickHouse's text index does the same ("a dictionary scan"). The price: a walk for each segment, all span lists of the matching words, and the limit for several pieces. | F38 |
| D49 | The parts of a token count are inside it: cached tokens (read, write) are a part of `inputTokens`, reasoning tokens a part of `outputTokens`. Total = input + output. A span with a part above its whole is refused. | The OpenTelemetry rule. A sum that adds the parts counts tokens twice, and a silent fix hides a wrong sender. | F39 |
| D50 | Time to first token is milliseconds after the start of the span, not a clock time. A trace's value is from its start to the earliest first token of any span. | The OTel attribute is a duration; a percentile needs one column; an upsert that moves the start cannot break it. The trace value is what the user waited for. | F39 |
| D51 | A cost from a price table (dollars per million tokens, exact model names) is computed once in `write`, before the log record, and stored with a flag. A given cost wins. No model, no cost: never a guess. No price list ships. | Old spans keep their cost when prices change (3 of 10 products say so). A replay must not compute: the table can differ by then. A shipped list goes stale and makes wrong bills look checked. | F39 |
| D52 | Search in error messages is a field of its own (`errorText`); `text` stays input and output. No text search inside attribute values. | Old requests mean the same. Attribute values are whole terms in the index; a second, tokenized field has a size nobody measured. | F39 |
| D53 | Import (`magpie-server import`) sorts the input by the start of each span: sorted pieces in temporary files, then one merge, written by one indexing thread. Inside one minute the spans of one trace follow each other. Formats: Magpie export lines, OTLP/JSON lines, LangSmith runs. | Files must follow time (D35, F28), and the time range is not known before the data is read, so buckets by time do not work; sorted pieces do. The start of a trace is not known until all input is read; a long trace comes in pieces, as in live traffic. LangSmith is the only product with a real sample of an export row in its public docs. | F40 |
| D54 | Import always uses `upsert`. A rerun is the restart; there is no resume. | A rerun after a stop must store nothing twice, and a resume point adds state that can be wrong. The price: a rerun reads the input again. | F40 |
| D55 | An `upsert` of a span of a trace that is new in this commit (no summary in the index) asks the index for no delete. | Tantivy keeps every delete in memory while a merge runs: 613 MB against 232 to 256 MB on an import of 810,000 spans. A trace with no summary has no span in the index (the writer already relied on that for summaries). | F40 |
| D56 | Amends D35 and D47. A finished span segment stays finished until a third of it is deleted, also when its live documents fall under half the cap; in the traces index only live documents count. A purge writes each segment that holds dead documents together with the neighbours that the merge rule would join after it, so each live document is written once; the groups come from the rule's own code (`purge_plan`). | A small delete opened every finished segment: 8.2 M of 9.5 M spans written again (F37). With the rule fixed alone, the purge wrote 15.7 M: small segments were written, then merged. In the traces index the new rule gave 21 segments against 14 in the live scenario. A second ordering in the purge would drift from the rule. | F41 |
| D57 | Sums of scores are a call of their own (`aggregate_scores`), not a target of the span aggregate. | The row is different (an average as a float, counts per label), 4 products have a score view of their own, and old requests see no change. | F42 |
| D58 | In a sum of scores, the trace side (a filter on traces, a group by a trace field) is a join at query time, not a copy onto the score at write time. | A score often comes before its trace is complete, and a trace changes later: a copy is then wrong or must be written again at every commit that touches a trace. A join also groups by any attribute. The price: each query reads the summaries of the scored traces, and there are no saved sums. | F42 |
| D59 | A score has one target (a trace, a span or a session) and a type (`number`, `boolean`, `category`). Its key is target, name, source, author and eval id. A category is not in an average. | 5 products score sessions; a pass rate and an average must not mix; two judges must not replace each other. Old keys do not change. | F42 |
| D60 | Scores on a session go with `delete_session`, and with a delete or a drop of the last trace of the session. `delete_trace` of one trace leaves them. | A privacy delete must take every grade of the conversation. A session that still has traces keeps its grades. | F42 |
| D61 | S3 is a mode of the server, built in `crates/s3` (the library `magpie_s3`) on top of the core. The core did not change. | `Store::on_commit` and `Store::open_on` (D26) were enough. S3 code and its dependencies stay out of the library that apps embed. | F44 |
| D62 | A file in the bucket is at `seg/<writer id>/<file>`; the manifest gives the key and the size of each file. | Two writers that start from one commit can each make a delete file with the same name and other bytes. With a folder per writer, none can overwrite the other. | F44 |
| D63 | A writer takes the store with a manifest of its own (next number, next epoch) before it opens the store. A manifest is made only if it is not there (`If-None-Match: *`). Upload interval 10 s, lease 60 s; an idle writer renews at half the lease. The writer checks at start that the bucket refuses a second create. | It never writes on top of a manifest it has not seen. 10 s is what is lost with the disk; one failed renewal does not lose a 60 s lease, and a dead writer can be replaced after a minute. A bucket that does not refuse would let two writers in. | F44 |
| D64 | A folder with a store is refused when it or the bucket would lose writes: a folder older than the bucket, a store the bucket never saw, or another writer wrote since. An empty folder downloads; the folder that made the newest manifest goes on. `--s3-take-over` only skips the lease. | Never lose writes silently. The server cannot know which side the user wants to keep. | F44 |
| D65 | Cleanup keeps a manifest while it is the newest, and for the grace time (30 min) after the next one was made; files that no kept manifest names are deleted. A reader retries once on a missing file. | A reader gets the full grace time from the moment its manifest is replaced. Other engines wait 32 min (Quickwit), 1 h (Tempo), 2 h (Loki). | F44 |
| D66 | No S3 with `--tenants-dir` in this version. The write log stays on the writer's disk. | Tenants need a tenant list from the bucket, one cache limit for all, and uploads without a thread per open store. A log in the bucket costs a request per write batch. Both are named as limits. | F44 |
| D67 | A trace with 256 spans or more keeps, in the writer, the places of its spans by span id and a running summary (`Facts`, `Running`). A commit moves the summary by the spans that went and came. Smaller traces keep the plain list. The rules of a summary are in `Running` only. | The work of a batch must not grow with the trace: an agent that runs for hours makes a trace of 100,000 spans. An index and a running summary for every small trace would cost memory and gain nothing. A table with its own copy of each id cost 145 to 210 bytes more per span. | F45 |
| D68 | When the writer thread ends by a panic, it marks the store as failed and wakes the callers. | A caller that waited for room in the queue waited for ever. | F45 |
| D69 | `Options::docstore_block_bytes` (default 16,384) next to `compression`. A writer applies both at every open, for the files it writes; old files stay readable, and a store opens with any other value. The default does not change yet. | Bigger blocks are the lever on disk (0.722 to 0.418 on `heavy` with zstd 9 and 1 MB), but a list with previews gets 17 to 25 times slower, because each row unpacks a block. The default changes when previews no longer read the stored spans. | F46 |
| D70 | A reader keeps at most about 4 MB of unpacked blocks per segment, and never more than Tantivy's 100 blocks. | With 1 MB blocks, 100 blocks per segment would be 100 MB per segment. | F46 |
| D71 | In place of D33: previews are kept in the trace summary (the first 200 characters of the input and of the output) and made by the summary rule in `trace::Running`. A list that asks for more reads the stored span for the texts that are longer. A session row keeps no text: its list reads the summaries of its first and last trace. | A read of a stored span unpacks a whole block: with 1 MB blocks a list of 50 traces unpacked 51 MB. 200 is what session rows and every caller in the repo ask for. The price: a second copy of up to 400 characters per trace (0.02% to 3.4% of raw). A text in the session row could stay after its trace left the session. | F49 |
| D72 | The traces index has its own doc store settings: blocks of 16,384 bytes and zstd level 3 (LZ4 if the store is LZ4), whatever the span index uses. | Summaries are small and are read one by one for lists; big blocks would bring the cost of F46 back. | F49 |
| D73 | A page of spans reads its stored spans in the order of the doc store. | Each block is unpacked once, also when several rows of the page are in it. | F49 |
| D74 | The default packing of the stored spans is zstd level 9 in blocks of 1,048,576 bytes (before: level 3, 16,384). The traces index keeps D72. | Disk is the measured loss; this gives 9 to 42% less disk at the same write speed, and lists of traces and sessions do not read stored spans any more (D71). The price: a read of a whole trace 0.3 to 0.5 ms (before 0.005 to 0.14), a page of 50 search results with previews 2.9 to 6.2 ms (before 0.7 to 0.9). No format change (D69). | F50 |
| D75 | Pieces in the shape of step 1b (every long text in pieces, the text index on the pieces only) are not built in the store. The work goes on with: a list of the words of a span on the span, without positions, for word searches; pieces only for a text that repeats. | The stop rule (a word or phrase search more than 3 times slower) is broken: a common word 2.4 to 18 times slower for a list, 70 to 263 times for a count. The size win where text repeats (0.495 to 0.036) and faster phrases there are worth a second shape. | F51 |

## What we do not build

| Not building | Why |
|---|---|
| Our own index format or text engine | Tantivy is done and measured. (F2) |
| Our own query language | Prior art exists (TraceQL). Start with a typed API. (F13) |
| A trace-level query layer for other databases | Already exists in Mastra and in TraceQL tools. (F13) |
| A plugin for ClickHouse or DuckDB | They lose on text search by 10x to 1,000x, and phrase search stays slow with an index. (F2, F4) |
| A wrapper around LanceDB or Quickwit | LanceDB has no count and no sums. Quickwit is a server with no joins. (F6) |
| A layer on ParadeDB, Elasticsearch, Doris, GreptimeDB or OpenObserve | All are servers. The two with object storage (GreptimeDB, OpenObserve) are 100x or more slower on text search. ParadeDB is fast, but its data is Postgres pages, not immutable files. (F14) |
| Many writers on many machines | Not needed for the goal. Kept possible by the file layout. |
| A web UI | Other tools have one. Magpie is the storage under them. |
| LLM features (topic clustering, pattern finding) | A product on top of a store. The store comes first. |
| A separate blob store for big spans | Spans of 200 MB index and search correctly. (F9) |

## Data shape

Name the shape before the code.

**Span** (one document in the index):

| field | type | indexed as |
|---|---|---|
| `trace_id`, `span_id`, `parent_span_id` | string | exact match, column |
| `started_at`, `ended_at` | time (ms) | column, range |
| `name`, `kind` (`llm`, `tool`, `agent`, ...) | string | exact match, column |
| `model`, `user_id`, `session_id` | string | exact match, column |
| `input_tokens`, `output_tokens`, `total_tokens`, `cost` | number | column |
| `has_error` | bool | column |
| `error` | text | full text |
| `input`, `output` | text | full text with positions, stored |
| `attributes` | JSON | stored; chosen keys promoted to columns by config |

**On disk:**

```
store/
  manifest.json        which segments are live, and the last log number that is inside them
  wal/000123.log       spans accepted but not yet committed to a segment
  segments/<id>.*      immutable Tantivy segment files
```

Four rules that keep the scale path open:

1. A segment file never changes after it is written.
2. Every write batch gets a number that only goes up.
3. The manifest is the only thing that says which files are live. Readers start from it.
4. All file access goes through one interface (`object_store`), also on local disk.

## Steps

One step per sitting. Each ends with a check that fails if the step is broken. A step is not done until the 8 benchmark checks still pass.

| step | build | done when | closes |
|---|---|---|---|
| 1 | Cargo workspace. `magpiedb` crate with the span schema above (D3, D8) and `Store::open`, `write(spans)`, `commit()`. Move the Tantivy benchmark onto this crate. | The 8 queries pass through `magpiedb`. Times are within 10% of `bench/tantivy`. | |
| 2 | Query API: `search(text, filters, sort, limit)`, `count(...)`, `get_trace(id)`, `aggregate(group_by, sums, filters)`, `traces_where(any_span: [...])`. | Each of Q1 to Q8 is one API call, checked against truth. | |
| 3 | Zstd for the document store. Measure. | Disk / raw on heavy data is reported for LZ4 and zstd, with query times for both. | O2 |
| 4 | Write log (D6): append, fsync, replay on open, truncate after commit. | Kill the process at a random point during ingest, 100 times. After restart, every acknowledged span is there and none is there twice. | O7 |
| 5 | Commit timer and background merge policy (D5, D9). Byte limit at ingest (D10). | The freshness test runs through `magpiedb` for 30 minutes: p99 write-to-searchable under 1 s, segment count stays bounded, memory stays bounded with 50 MB spans. | O3, O4 |
| 6 | Span updates: `start` then `end`, late scores (O6). First design to test: buffer open spans in the write log and index a span once, when it ends or after a timeout; late scores as small separate documents joined at read time. | A trace written as start and end events gives the same query answers as the same trace written whole. | O6 |
| 7 | Manifest and the `object_store` interface, local disk only (rules 1 to 4). | All tests pass with every file read and write going through the interface. | |
| 8 | Object storage: upload sealed segments, open a store from a bucket, local disk cache with range reads. Test on MinIO, then on real S3. | Cold open and cold query times on S3 are measured and written into FINDINGS. A second process can open the same bucket read-only and get the same answers. | O1 |
| 9 | Node binding with `napi-rs`: `open`, `write`, `search`, `getTrace`, `aggregate`. Prebuilt binaries for macOS and Linux. | `npm install` and a 10-line script that writes and searches spans. | |
| 10 | OpenTelemetry in: accept OTLP spans, map GenAI attributes to the span fields. | A real agent run exported with a standard OTel SDK is searchable. First real prompt data goes into the benchmark. | O5 |
| 11 | Optional: a thin adapter for a real framework (Mastra's storage interface was the first, because it has a large test suite to run against). Magpie is for any company; the main doors are OpenTelemetry and the library (PRODUCT section 3). | The framework's own observability tests pass on Magpie, and its text search works on input and output. | |
| 12 | Publish: README with the benchmark tables, the method, and the limits. | Someone else can run `bench/` and get numbers of the same shape. | |

Steps 1 to 5 are the engine on one disk. Steps 6 to 8 are the parts that are hard to change later. Steps 9 to 12 make it usable by others.

## Stop conditions

Stop and rethink if one of these happens. Do not push on.

| If | Then |
|---|---|
| Step 1: the `sstable` build is more than 2x slower than the default on the 8 queries | D8 is wrong. Re-test the trade against cold-read cost. **Happened: D8 reversed (F16).** |
| Step 5: memory or segment count grows without bound in the 30-minute run | The commit-timer design (D5) is wrong. Look at Braintrust's log-merge design again. |
| Step 6: no update design keeps Q4 and Q7 within 2x of today's times | Tantivy's no-update model does not fit traces. This is the largest unknown in the plan. |
| Step 8: a cold query from S3 with the local cache takes more than 5 s | The object-storage goal is not met. Magpie is then "local with backup to S3", and SQLite with FTS5 plus a replication tool is nearly as good. Say so in the README. |

## Scale path

Not built now. Kept possible by the four file rules.

| later | what changes | why it is possible |
|---|---|---|
| More readers | Start more processes that open the same bucket read-only. | Segments never change. The manifest says what is live. |
| Writer and readers on different machines | Readers poll the manifest. | Same. |
| More than one writer | The write number moves from the process to a shared service. Each writer makes its own segments. One compactor merges. | Rule 2. This is the hard one: months of work. |
| Many tenants | One store per tenant, one prefix per store in the bucket. | A store is only a directory. |
| Heavy analytics (group by 100,000+ keys) | Export segments' columns to Parquet for DuckDB. | Tantivy lost this one case by 20x (F8). It is not a trace query, so it can wait. |

## Stack

| part | choice |
|---|---|
| language | Rust |
| index, columns, document store | `tantivy` 0.27, FST dictionary, zstd document store |
| files | `object_store` crate |
| write log | our own append-only files |
| Node binding | `napi-rs` |
| Python binding (later) | `pyo3` |
| span input | OTLP via `opentelemetry-proto` |
| local object storage for tests | MinIO in Docker |
| tests | `bench/` (8 known-answer queries, two data sizes) plus `cargo test` |
