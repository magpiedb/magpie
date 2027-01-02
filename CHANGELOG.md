# Changelog

Every package of a release has the same version: `magpiedb` for Rust, Node.js and Python, and `magpie-server`.

## Unreleased

- Search only the [input or output of a span](docs-site/queries/text-search.mdx) with `inputText` or `outputText`. The viewer offers the same choice. Existing `text` searches still check both. Delete filters refuse the new conditions.
- In Rust, `Filter` gains `input_text` and `output_text`. If you list every field, add these with `None` or use `..Default::default()`.
- In Rust, the crate says that it needs Rust 1.89. An older Rust now stops with one line that names the version.

## 0.5.0 (2027-01-01)

Old runs can take much less disk with the tight pack, and a lost disk can take no answered write with `--s3-ack bucket`. Both are off by default.

**This release changes the store format, from 14 to 15.** A store of 0.4.0 or older needs one upgrade step: `magpie-server upgrade --dir <folder>`, or `--upgrade auto`. The step copies no span, and `--undo` goes back until you finalize. After it, 0.4.0 refuses the store: [Upgrade a store](docs-site/operations/upgrade.mdx), [F231](docs/FINDINGS.md).

- **Old runs can take much less disk: the tight pack.** With `--pack-after 7d`, the texts of runs older than 7 days move into pack files, in the background. Every query answers as before; a text search in old runs is slower. On real agent runs the store took 3.6 to 3.7 times less disk. Off by default: [The tight pack](docs-site/operations/tight-pack.mdx).
- **In the libraries:** `Options::pack_after` and `Store::pack_status` in Rust, `packAfterMs` in Node.js, `pack_after_ms` in Python.
- **`GET /v1/storage` shows the packs** of a store (`packs`, with `lastError` when pack work failed; the log has it too), and the answer of `POST /v1/purge` says what it did to them.
- **A text search has a work limit in packs.** One that would open more than 2,048 MiB of packed text gets `400` with the ways to narrow it. `--pack-scan-mb` changes the limit.
- In Rust, `Options` has three new fields (`pack_after`, `on_pack_error`, `pack_scan_bytes`; `..Default::default()` fills them), and `PurgeReport` has five.
- **Reading one span, a diff or a page of an agent does far less work.** 100 single spans need 60 times fewer instructions, 20 whole traces half: [F205](docs/FINDINGS.md).
- **A read-only server on S3 asks the bucket about half as often** for a trace or a span that is not in its cache: [F205](docs/FINDINGS.md).
- **An open store with no data takes about 2 MB of memory**, not 7. A server with many tenants gets the most of it: [F222](docs/FINDINGS.md).
- **A store with no traffic gives its memory back.** After 15 minutes with no write, a store of 500,000 spans takes 74 MB, before 530 MB. The next write to an old trace first reads what it needs of that trace from the index, once: [F224](docs/FINDINGS.md).
- **A small commit does a quarter less work.** A commit of one span needs 46 million instructions, before 63 million: [F223](docs/FINDINGS.md).
- **A small commit to a large store opens only what is new.** With 753 finished parts of a store it opened 769 of them again after each commit, and now 3: [F225](docs/FINDINGS.md).
- **The first text search of a server that reads from S3 makes fewer requests.** A count with an empty cache made 3 to 6 requests in a small test store, before 9 to 17: [F220](docs/FINDINGS.md).
- **A lost disk takes no answered write with it: `--s3-ack bucket`.** `magpie-server --s3` can now answer a write when it is in the bucket. Start a new server with an empty `--dir` on the same bucket, and it has every write that was answered. Off by default: [Store on S3](docs-site/operations/s3.mdx), [F212](docs/FINDINGS.md).
- **`GET /v1/storage` says when a write is answered** (`ack`), and how the write log in the bucket does (`log`).
- In Rust, `magpie_s3` has `Ack` and `Prepared::open`. Two changes need an edit of your code: `magpie_s3::restore` takes `&Arc<Bucket>`, before `&Bucket`, and `WriterOptions` has three new fields (`ack`, `linger`, `no_lifecycle_rule`; `..Default::default()` fills them).

Before you turn it on: update every read-only server of that bucket. 0.4.0 and older refuse a bucket whose write log is in use, as a writer and as a reader. After one start with `--s3-ack disk` they work again.

### Fixed

- **A score with a key over 65,530 bytes is refused.** The key is its ids, name, source, author and eval id, with 3 or 6 bytes between them. Before, the same score written again was stored next to the first. A store that has one still opens.
- **A writer on S3 keeps its store while its uploads are slow or fail.** From 0.1.0 to 0.4.0 its lease could end then, also with the default 60 s. A second server on the same bucket could take the store with no `--s3-take-over`, and the first one refused writes from then on. Update the writer; no flag changes: [F227](docs/FINDINGS.md).
- **A purge now removes every file with deleted text before it returns.** Since 0.1.0, `purge_deleted` could return while such files were still in the store folder. They stayed until the next write was committed or a writer opened the store again; `close` did not remove them: [F228](docs/FINDINGS.md).
- **A read-only server on S3 no longer keeps purged data in its cache.** From 0.1.0 to 0.4.0, blocks of deleted and purged traces stayed in `--cache-dir` until the cache was full. Now they go when the server moves to the newer manifest, or starts. Update every read-only server: [F229](docs/FINDINGS.md).
- **A background merge no longer saves a part of a commit that failed.** Before, when a commit could not save on a full disk, a merge that ended after it could save its new spans under the place of the commit before. The next open then applied the same writes again, and counts were too high: [F230](docs/FINDINGS.md).

## 0.4.0 (2026-12-27)

Repeated text is stored once, by default, so a store of agent traces is much smaller. The store format is the same, so there is no upgrade step.

### Repeated text is stored once, by default

An agent sends its whole chat again with each call. Magpie now keeps a repeated piece of a long text one time, for the texts of one trace and hour. Every read gives the whole text back. Up to 0.3.0 this was the option `pieces`, off by default.

- **Stores can be smaller.** All seven full test data sets are, by 1% to 78%: [F168](docs/FINDINGS.md).
- **What is shared.** Texts of the same trace and hour that have at least 1 KB, and 1/16 of their length, in common. Magpie may also cut a new text of a kind that often repeats. The other texts are written whole.
- **Nothing to do.** The store format is the same, so there is no upgrade step, and 0.3.0 can open the store again. Texts that are in a store stay as they are when you change the option.
- **To turn it off:** `--pieces off` on `magpie-server` and `magpie-server import`, and `pieces: false` in Rust and Node.js, `pieces=False` in Python.
- **An old `--pieces` alone still means on.** Only the word `on` or `off` right after it is its value. When an import finds a file of that name, it stops and asks which one you mean: `--pieces=on ./off`.
- **A wrong value is refused.** `--pieces=no` meant "off" with no message. Now the server says that it takes `on` or `off`, and does not start.

What it takes:

- **Memory for the open traces.** Up to 128 MiB more for each store. It goes after 15 minutes with no write.
- **Memory of the texts it has seen.** Up to 64 MiB for all stores of a process together, plus 64 KiB for each store. It goes after 15 minutes with no write.
- **Memory for text searches.** Up to 64 MiB for each store, taken when a search needs it. It stays until the store closes. [All limits of memory](https://docs.magpiedb.com/operations/errors-memory#write-memory).
- **A first load of a lot of data takes longer.** About 1.5 times on the clock, with about the same CPU: a 4.8 GB data set loaded in 17 s, before 12 s. Searches take as long as before: [F211](docs/FINDINGS.md).
- **A very small store can be larger:** 29 KB for 1,000 spans of real chats: [F173](docs/FINDINGS.md).
- **A very broad search can be refused.** A `contains` or `prefix` with several words stops when it matches more than 16,384 different words in one part of the store. With `NOT` and after deletes, a store with pieces can refuse a search that a store without them answers.

### Faster

- **A steady small load writes much less to disk and to S3.** At 20 spans a second: 247 MB in 6 minutes, before 1,385 MB. No gain when each span is sent twice. A phrase search on a large store with live writes takes longer, about 7 ms, not 4: [F202](docs/FINDINGS.md).
- **A trace id or a span id over 65,530 bytes is refused.** The index cannot hold it. Before, a second version of such a span was stored next to the first, and `get_trace` did not find such a trace. A store that has one still opens.
- **Small commits flush the disk 29% less.** The answer to a write is not faster: [F199](docs/FINDINGS.md).
- **The viewer shows where a search matched sooner.** The rows of a list share their searches: 3 to 14 for 50 rows, not 50. Behind an HTTP/2 proxy only a `*piece*` search shares. There, the last rows of long loops with few different words come later: [F200](docs/FINDINGS.md).
- **The summary strip is faster for searches with a condition on spans or scores.** A `*word*` search over 1.2 million spans with many ids took 24 s and now takes 4 s: [F201](docs/FINDINGS.md).

### Fixed

- **An upgrade names a full disk.** An upgrade on a disk that filled up could stop with "An index writer was killed". Now the message says that the disk is full. The store was not changed, before and now.

## 0.3.0 (2026-12-26)

Faster commits and searches, a lighter viewer, and a safer S3 writer. The store format is the same, so there is no upgrade step.

### Before you update

- Stop the server, copy its folder, change the program, start it again.
- **The way back to 0.2.1.** Start 0.3.0 once and stop it normally, then start 0.2.1. After a crash of 0.3.0, 0.2.1 can refuse the store until you do this.

### Fixed

With `--s3`:

- **A server starts again after a kill in the middle of its start.** Its own late request could land after the restart. The server then took it for another writer, and refused its own folder: [F197](docs/FINDINGS.md).
- **The bucket never goes back to an older commit.** When the answer to an upload was lost and the next upload failed, a renewal of the lease could put the commit before it on top, until the next upload that worked: [F196](docs/FINDINGS.md).
- **A failed upload to S3 goes on where it was.** When one file of a commit keeps failing, the next try sends only the files that the bucket does not have. Before, each try sent all of them again: [F192](docs/FINDINGS.md).

Every store:

- **A delete with a score bound that is not finite is refused.** Infinity or NaN in `ScoreFilter` `min` or `max` went into the log as "no bound". The call deleted nothing, and an open after a crash or a restore deleted the trace.
- **Writes stay in their memory limit.** The error text of a span now counts for the commit, as its input does. Before, a store with no commit timer could hold any amount of error text: [F178](docs/FINDINGS.md).
- **The open after a crash stays in the limit too.** It applies the write log one record at a time and commits as it goes. Before, it held the whole log at once.
- **Deletes of traces count for the commit.** Before, a store with no commit timer held about 3.5 KB for each `delete_trace` until a commit came from something else.
- **A restore gives the outcome of each delete.** The word limit can refuse a delete by a `contains` or `prefix` filter, by the parts of a store. The log now holds the outcome of each delete, also when an open decides it after a crash. A restore from a copy of the log sink gives the first answer: [F181](docs/FINDINGS.md).
- **A restore takes the log sink in its open.** The open of a restore can now write the outcome of a delete. Open it with `strict_log` and the same sink ([guide](docs/guide/log-sink.md#get-the-writes-back)). A restore opened with no sink that wrote an outcome cannot take the old sink later: the open refuses it, and no write is lost.

### Faster

- **Commits on stored traces are faster.** New spans on 2,000 stored traces commit 3.0 times as fast, and 4.9 times after a restart. Spans written a second time: 3.2 times as fast: [F187](docs/FINDINGS.md).
- **Word searches do less work.** Counts of words need 14% to 66% fewer instructions than in 0.2.1, by kind of search. Lists cost about the same or less: [F175](docs/FINDINGS.md).
- **A diff of two runs does less work.** 500 against 500 steps need 58 to 66 times fewer instructions than before. No win when each step is stored far from the next: [F190](docs/FINDINGS.md).
- **The summary strip of the viewer is faster on large stores.** `POST /v1/traces/stats` over 90,000 traces needs 91 times fewer instructions, with the same answer: [F194](docs/FINDINGS.md).
- **Score conditions read less.** A trace list or a sum of scores for one trace or one user no longer reads every score of the store. For all traces it does a third to a quarter of the work: [F195](docs/FINDINGS.md).
- **Fewer files after a large load.** A load of real chats ends in 1 segment, not 2, and takes 0.9% less disk: [F176](docs/FINDINGS.md).
- When more than half of the documents in `traces/` are old versions, and more than 10,000, the merges take them out at once.

### Server and viewer

- **Faster reads for more disk.** `--store-block-kb 256` packs the stored spans in smaller blocks. The default does not change. Short made-up prompts: a trace that is not in the cache reads about 3 times as fast, for 3% more disk. Long prompts: 19% more disk and no clear gain for a trace: [F189](docs/FINDINGS.md).
- **`magpie-server` on Linux gives memory back.** After big answers or big bodies it returns the free memory to the system, at the first second with no traffic. After 16 people opened a 100 MB trace at once it kept 1.8 GB; now 0.14 GB: [F193](docs/FINDINGS.md).
- **The web viewer survives a dropped connection.** An answer cut in the middle is asked again. If it stays cut, the page says so, and a live list comes back by itself. Before, the page showed "Something went wrong!" until a reload.
- **Long traces are lighter.** Over 500 loaded spans, the page holds only the rows near the visible part: 40 rows, not 2,000, for a trace of 2,000 spans. A new selection draws two rows again, not all: [F191](docs/FINDINGS.md). Ctrl+F of the browser then finds only those rows.
- **Long traces open faster.** The engine reads the tree of 2,000 spans in 5 ms, before 37 ms: [F198](docs/FINDINGS.md).
- **A big trace no longer makes other requests wait.** Its JSON is written on a thread of its own: [F198](docs/FINDINGS.md).
- **The model column loads with a few requests.** A session of 500 traces sent 500, and now sends 7: [F198](docs/FINDINGS.md).
- **An agent reads a trace over MCP faster.** `get_trace` with 25 spans takes 4 ms, before 24 ms: [F198](docs/FINDINGS.md).
- **A bucket that cannot be used gives one log line**, and a reminder every 10 minutes, not a line for each try.
- **A read-only server on S3 downloads shorter lists.** An idle one gets 97% fewer bytes of list answers. The number of requests is the same: [F198](docs/FINDINGS.md).

### Repeated text stored once: `--pieces`

The option keeps a text that repeats inside a trace once. It is off by default. It now works well in three more cases ([F173](docs/FINDINGS.md)):

- **Many traces open at once.** With 90,000 open traces the store is 5% smaller than without the option, for 16% more CPU work (counted instructions). Before, it was 8% larger, for 19 times the work.
- **Many tenants.** 100 busy stores hold 47 MB more than without the option, not 117 MB. After 15 quiet minutes it is 0.3 MB.
- **Word search.** With the option a count of a word does 1.00 to 1.08 times the work of one without it. Before, 1.12 to 3.10 times: [F175](docs/FINDINGS.md).
- A store made without the option now also shares the new texts of its old traces.

## 0.2.1 (2026-12-14)

Better texts. The programs work as in 0.2.0, with the same store format.

- The pages on npm, PyPI, crates.io and the server's README are short: install, one example, and links to the docs.
- The help texts in your editor and on [docs.rs](https://docs.rs/magpiedb) are short paragraphs and lists.

## 0.2.0 (2026-12-14)

### Update if you run 0.1.0

Two faults of `magpie-server` 0.1.0 can lose data:

- **A tool call could lose a key.** `{"id": "orchard", "value": "Mumbai"}` was stored as `Mumbai`. New spans [keep every key](https://docs.magpiedb.com/reference/mapping-cost-masking#mapping-from-an-opentelemetry-span-to-a-magpie-span). Stored spans, LangSmith imports too, stay as they are.
- **A failed start could delete old traces.** With [`--retention`](https://docs.magpiedb.com/operations/data-lifecycle) and a port in use, the server dropped old spans, then ended.

With `--s3`, read [Fixed](#fixed) too: one is a security fix.

To update, stop the old program, copy the store folder, and start 0.2.0 on it ([steps](https://docs.magpiedb.com/operations/durability-upgrades#from-0-1-0-to-0-2-0)). The store format is the same, and you can go back to 0.1.0.

### Before you update

**Stored data**

- Model calls with tokens, a known model and no cost of their own now [get a cost](https://docs.magpiedb.com/reference/mapping-cost-masking#the-price-table). Your `--prices` file goes before the built-in prices; `--no-builtin-prices` turns those off. Stored spans do not change, so a sum over the update day has both kinds.
- New OpenTelemetry spans have [`magpie.mapping` 4](https://docs.magpiedb.com/reference/mapping-cost-masking#mapping-from-an-opentelemetry-span-to-a-magpie-span), not 3: nested tool values are indented, and Langfuse SDK attributes are read.
- [GenAI log events](https://docs.magpiedb.com/guides/genai-events) are stored, as spans of kind `gen_ai.events`. 0.1.0 refused them.

**Server**

- Keep your `--dir`. Without it, the server starts on a new store in a [default folder](https://docs.magpiedb.com/reference/server#store-and-network).
- The start message is a list. The ports are in the row `Send traces`.
- [`import --memory-mb`](https://docs.magpiedb.com/reference/import#memory) limits the whole import. The default was 1024, now a quarter of the memory, 1 to 2 GB.

**HTTP API**

- Answers have [more fields](https://docs.magpiedb.com/queries/quick-queries#read-the-answer), such as `startedAtIso` and `costUsd`, and JSON ends with a newline. No old field changed.
- The text of a `400` is longer and ends with [an example](https://docs.magpiedb.com/queries/quick-queries#what-if-a-query-is-wrong).
- [`POST /v1/traces/stats`](https://docs.magpiedb.com/reference/api/traces-stats) with a wrong query on an empty store: `400`, not `200`.
- `POST /v1/scores` on a [full disk](https://docs.magpiedb.com/operations/disk-full): `503` with `Retry-After`, not `500`.

**Libraries**

- A [bulk load](https://docs.magpiedb.com/libraries/write-spans#load-a-lot-of-spans) takes up to a quarter of the memory (at most 2 GiB). `load_memory_bytes: 0` gives the old behavior.
- During it, the store commits after 10 seconds or, with 2 GiB, about 700 MB of text, not after `commit_interval`. With the timer off, only the text counts.
- Rust: a `match` on `magpiedb::Error` needs an arm `_ =>`. `NeedsUpgrade` is new.
- Rust: `..Default::default()` of `SearchQuery`, `TraceQuery` and `SessionQuery` has [`limit: 50`](https://docs.magpiedb.com/libraries/rust), not 0.
- Rust: the engine has its own Tantivy, `magpiedb-tantivy`. A program that uses `tantivy` itself gets both.

**S3**

- A writer whose folder is behind the bucket [catches up](https://docs.magpiedb.com/reference/server-s3#a-folder-that-is-behind). Before, it did not start. A folder with writes that are not in the bucket is still refused.
- Two writers that start together: [one stops](https://docs.magpiedb.com/operations/s3#keep-one-writer), also with `--s3-take-over`. Use that flag by hand, once: a service that restarts with it takes the store again.

### New

**Questions**

- [Why](https://docs.magpiedb.com/queries/why): what failed runs have and good runs do not.
- [Diff](https://docs.magpiedb.com/queries/diff): two runs side by side, and the first step that differs.
- [Steps](https://docs.magpiedb.com/queries/steps): find runs by what happened, in order.
- [Quick queries](https://docs.magpiedb.com/queries/quick-queries): `"q": "refund is:error"`, `"from": "24h"`, `"text": "refund"`.
- The [viewer](https://docs.magpiedb.com/reference/viewer#search-syntax) searches as you type, and `kett` finds `kettle`. For the whole word only, type `"kett"`.
- Token and cost sums in the buckets of [`POST /v1/traces/stats`](https://docs.magpiedb.com/reference/api/traces-stats).

**Agents and SDKs**

- MCP [browser login](https://docs.magpiedb.com/guides/mcp#log-in-from-the-browser): no key in the agent's config.
- [MCP](https://docs.magpiedb.com/guides/mcp) tools `query`, `diff_traces` and `why_traces`, three prompts, and `magpie-server mcp configure`.
- The [Langfuse SDK](https://docs.magpiedb.com/guides/from-langfuse) (v5) works with only its settings changed.
- `gen_ai.evaluation.result` events [become scores](https://docs.magpiedb.com/guides/genai-events#evaluation-results-become-scores).
- [`magpie-server setup`](https://docs.magpiedb.com/reference/doctor-setup#magpie-server-setup) knows apps that call the OpenAI or Anthropic SDK.

**Operations**

- [`magpie-server demo`](https://docs.magpiedb.com/quickstart): sample runs.
- [`magpie-server backup`](https://docs.magpiedb.com/operations/backup-import#the-backup-command): copy a store while the server writes (Linux and macOS).
- [`magpie-server upgrade`](https://docs.magpiedb.com/operations/upgrade): for a later store format.
- [Cost](https://docs.magpiedb.com/reference/mapping-cost-masking#cost): list prices of 65 models, a `--prices` file that is read again on a change, and the cost of tools.
- [API keys](https://docs.magpiedb.com/operations/keys-tls#turn-on-api-keys) with an end date, and `keygen --keys-file`.
- [Retention](https://docs.magpiedb.com/operations/data-lifecycle) per tenant, and a log line for each drop.
- [`GET /metrics`](https://docs.magpiedb.com/operations/metrics) for Prometheus, with a Grafana dashboard.
- A [Helm chart](https://docs.magpiedb.com/operations/kubernetes).
- A [Grafana data source](https://docs.magpiedb.com/guides/grafana), not signed yet.
- [Your own web app](https://docs.magpiedb.com/guides/build-your-own-ui): `--cors-origin` and an OpenAPI document.
- S3: [`--copy-dir`](https://docs.magpiedb.com/operations/s3#keep-a-full-copy-on-its-disk) keeps a full copy on a read-only server.

**Rust**

- [`Options::log_sink`](docs/guide/log-sink.md): every accepted write also goes to a second place.
- `backup`, `set_retention`, `find_trace_ids`, `on_retention_drop` and `merge_threads` ([docs.rs](https://docs.rs/magpiedb/0.2.0/magpiedb/)).

### Faster

One machine for each number. Limits: [docs/FINDINGS.md](docs/FINDINGS.md), by F number.

- [Bulk loads](https://docs.magpiedb.com/benchmarks#load): 3 to 7 times as fast on 16 CPUs, 3 to 5 on 10, 2 on 4 (F155, F172). Short questions are slower until the files are joined.
- Loads of agent runs that repeat the chat in each step: another 12% to 25% less time on 16 CPUs, 25% to 43% with no write log (F160).
- `magpie-server import`: 809,982 spans in 9.6 s, not 39.6 s, on 16 CPUs (F155).
- The newest 50 traces of one user: 0.52 to 0.72 of the old time on a MacBook (F153).
- The top 10 of 1,000,000 users by cost, 100 million made-up spans: 384 ms, not 2,639 ms (F118).
- A tenant store: [8 threads](https://docs.magpiedb.com/operations/errors-memory#threads-with-tenants), not up to 21.
- The option `pieces` makes all seven test data sets smaller, by 1% to 78%. Made-up worst cases grow by up to 10% (F168).

### Fixed

- A client that sends its whole body first gets [the `401`](https://docs.magpiedb.com/reference/server-limits#writes-at-a-time), not a broken connection.
- [`doctor`](https://docs.magpiedb.com/reference/doctor-setup#flags-and-variables) works on a system with no CA certificates.
- The [Vercel AI SDK setup](https://docs.magpiedb.com/guides/opentelemetry#set-up-your-framework) ends with `sdk.shutdown()`: a short script stored nothing.
- [Python](https://docs.magpiedb.com/libraries/python): `from magpiedb import Span` works at run time.
- Rust: a debug build panicked on a `not` around a phrase or a range.
- A closed store frees its folder at once, also with a child process running.
- S3, security: a made-up manifest in your bucket could write a file anywhere on the server's disk. Now refused.
- S3: a writer [keeps its lease](https://docs.magpiedb.com/reference/server-s3#one-writer) during a long upload. A writer that lost the store to another one is fenced when it comes back.
- S3: [an answer that never comes](https://docs.magpiedb.com/reference/server-s3#the-writer) to a small request costs about 2 s, not 30 s. A file over 512 KiB still waits 30 s.

## 0.1.0 (2026-12-06)

The first release.

### The engine (`magpiedb`, Rust crate)

- An embedded store for AI-agent traces: one folder, one writer process, any number of read-only readers. Built on Tantivy 0.27.
- Spans with input, output, error, attributes, events, tokens and cost; `write`, and `upsert` to replace a span (a span written at its start and again at its end).
- Full-text search over input and output: `words`, `phrase`, `contains`, `prefix`; `errorText` for the error message.
- Whole-trace queries (`find_traces`): conditions on the trace, its root span, any span and any score, with `and`, `or`, `not`.
- Sums (`aggregate`): group by a field, an attribute or a time bucket, a second key for time series, exact sums of tokens, cost, duration and errors, exact and approximate percentiles.
- Scores on traces, spans and sessions, and sums of scores (`aggregate_scores`).
- Sessions, cursor paging with no offset, previews of input and output, export as JSON Lines.
- Retention (`drop_before`, and the option `retention` for a drop every 10 minutes), deletes for privacy (by user, session, trace ids or filter) and `purge_deleted`.
- Masking of private data before the write log (built-in and own rules), and cost from a price table at write time.
- A write log with three durability levels (`none`, `os`, `disk`).
- A full disk: the store refuses new data before the disk is full, says so, and writes again by itself when there is room (F98). A delete whose query is refused leaves the store working, and the store opens again (F97).
- The option `pieces` (off by default; `--pieces` on the server and on `import`): a repeated piece of a long text is kept once, as a pointer. A store opens with either value.
- Store format 14:
  - The word lists and word places (`.idx`, `.pos`) are packed in blocks of 16 KiB (zstd level 1, a checksum for each block). A store is about 9% smaller, with the same answers. A damaged block is an error, never another answer.
  - On macOS a new segment file gives back the disk blocks that the file system kept past its end (about 35 MB less allocated disk on a store of 500 MB).
  - Every open reads the compatibility number of the store (`store.json` and the commit payloads) and refuses another number before it changes a byte.
- Tenants and threads: an open store holds 14 to 21 threads (13 and one for each CPU up to 8), and the system limits them (macOS 6,144 per process; the pids limit of a container).
  - The server reads the limit, warns at its start when `--max-open-tenants` does not fit, and keeps a reserve.
  - Before the threads run out it answers `503` `THREADS` with `Retry-After: 1`, and makes no folder for a new tenant.
  - A store whose commit got no thread is opened again at the next request for its tenant, also under steady load. A stop with such a store exits 0.
  - Every `503` over HTTP has `Retry-After: 1`.

### Node package (`magpiedb` on npm)

- The engine for Node.js (napi-rs). Every call returns a Promise and runs on a worker thread. Types in `index.d.ts`.
- Prebuilt binaries for macOS arm64 and x64, and Linux x64 and arm64 (glibc 2.17 or newer), one `magpiedb-<platform>` package each.

### Python package (`magpiedb` on PyPI)

- The engine for Python (pyo3). One abi3 wheel per platform for CPython 3.9 and newer; calls release the GIL. Types in `__init__.pyi`.
- Wheels for macOS arm64 and x64, and Linux x64 and arm64 (manylinux); a source package for other systems (needs Rust).

### `magpie-server` (downloads on GitHub Releases, a Docker image on ghcr.io; not on crates.io)

- Takes OpenTelemetry traces over OTLP (HTTP with protobuf or JSON, and gRPC), maps the GenAI conventions to spans, and serves the JSON query API.
- Ready-to-run archives for macOS arm64 and x64 (macOS 11 or newer) and Linux x64 and arm64 (glibc 2.17 or newer), with `SHA256SUMS`; the image `ghcr.io/magpiedb/magpie-server` for amd64 and arm64 (Debian 13 slim, a user without rights, a health check).
- MCP at `POST /mcp` (on by default, `--no-mcp`): six read-only tools for AI agents (find traces, search spans, read a trace, read a span, sessions, sums) over the query API, with its API keys and tenants; answers of at most 40,000 characters of JSON text. Both protocol eras: the 2025 `initialize` and 2026-07-28.
- `magpie-server doctor`: checks a running server (it answers, the API key, the version, one test span sent and found again) and prints the fix for each check that fails; `--json` for agents.
- `magpie-server setup`: finds the framework of a project and prints the install line, the environment variables and the code; it writes no file.
- `GET /v1/version` (read right).
- Tenants (one store each), API keys with read and write rights, TLS, a read-only web viewer, masking, price tables, retention, and `import` of old traces (Magpie JSON, OTLP, LangSmith).
- Request limits that take an OpenTelemetry SDK's full batch:
  - The largest request is 64 MiB by default, the default that the OTLP spec recommends (it was 16 MiB).
  - So 512 model calls of 50 KB in one export (about 26 MB) are stored over HTTP and gRPC. Before, every such batch got `413` and the SDK dropped it.
  - `--max-mapped-bytes` is 2 times the body limit by default (it was 4 times): with your own `--max-body-bytes`, set it if you need more.
  - Over HTTP, a body over the limit (by at most 64 MiB) is read to its end, so the client gets the `413` and not a broken connection.
- GenAI mapping 3: the server also reads the text that agent frameworks send in their own fields, so a search finds it (F110):
  - Claude Code and the Claude Agent SDK: `user_prompt`, the `tool.output` event.
  - The agent span of Pydantic AI: `pydantic_ai.all_messages`, `final_result`.
  - The events of LlamaIndex's own OpenTelemetry package: `LLMChatStartEvent` and others.
  - More: [the mapping table](https://docs.magpiedb.com/reference/mapping-cost-masking#text-of-agent-frameworks). Tokens stay on the model calls, so a sum over a trace counts them once.
- OTLP metrics and logs (`/v1/metrics`, `/v1/logs` and their gRPC services) get an OTLP partial success with every item rejected, and are not stored. The same checks as for traces: keys, tenants, limits and `BUSY` (F110).
  - Before, they got `404`, and an SDK that sends metrics (OpenLIT) logged an error at every export.
- `magpie-server setup` and the docs: LangChain and LangGraph call `wait_for_all_tracers()` before `force_flush()` (without it a short script stored no span); LlamaIndex (OpenInference, or its own package); the Claude Agent SDK.
- A busy server's `429` (`BUSY`) reaches its client over HTTP: the refused body is read and dropped (at most `--max-body-bytes`, within `--body-timeout`), so the client gets the `429` and not a broken connection.
- S3 mode: a writer uploads its commits; read-only servers read through a local cache.
  - Tested on MinIO and on real Amazon S3: the S3 tests on a real bucket, and one EC2 machine run as a company runs it (`docs/FINDINGS.md`, F94 and F95).
  - The faults of a real service (an answer that is lost after the write, `503`, a slow bucket) are also made on purpose in the tests.
  - The status says how far the bucket is behind the local store and counts every request to the service.
  - An error of the service shows its kind, status and code, never a URL or a key id.
  - What to set up on AWS: [`docs/S3.md`](docs/S3.md), section 7.

### Docs

- <https://docs.magpiedb.com>: the quick start, guides for OpenTelemetry, queries and MCP, the reference, and a page that sets up tracing with a coding agent. An agent skill to query traces: `npx skills add https://docs.magpiedb.com`.

### Limits

- No prebuilt binary for Windows or for Linux with musl (Alpine).
- Every measurement in `docs/FINDINGS.md` is from one machine; its limits are written next to each result.
