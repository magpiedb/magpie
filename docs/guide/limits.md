# Limits

What Magpie does not do today, and where it is weak. Each line names its source: a file in this repo, a test or a measurement. "Not measured" means nobody measured it yet.

These limits are of release 0.2.0 ([how to get it](quick-start.md)). An F number is a section of [`docs/FINDINGS.md`](../FINDINGS.md). The same limits on the docs site: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits).

## The store

- **One writer per store.** Only one process may write to a store folder at a time. A second writer is refused; read-only opens are fine. With many app instances, send to one `magpie-server`. (`crates/core/src/store.rs`: `another writer has this store open`.)
- **No replication and no failover.** No second live copy takes over.
  - With `--s3`, read-only servers can answer queries from the bucket, but the writer is one process on one disk.
  - If its disk is lost, the writes after its last upload are lost: about 10 s with the defaults. From the next release, `--s3-ack bucket` loses no answered write. ([What can be lost](../../crates/server/docs/reference.md#what-can-be-lost).)
  - Only in the Rust library: a [log sink](log-sink.md) gives a copy of every write-log record to a second place before a write returns. A person then makes the store again from a backup and that copy. It is not a live copy.
- **Not encrypted on disk.** Anyone who can read the folder can read all of its data. Use an encrypted disk or bucket. ([`SECURITY.md`](../../SECURITY.md).)
- **An upgrade in place stops the store.** It takes no writes and no reads while `magpie-server upgrade` runs. The upgrade was tested with a test format only (with a bucket: on MinIO), because no release changed the format yet. A store of 0.1.0 needs none. ([Upgrades](operations.md#upgrades-and-the-store-version).)
- **Each backup copies the whole store.** There is no incremental backup. ([Backup](operations.md#backup); `crates/server/tests/backup.rs`.)
  - `magpie-server backup` works on Linux and macOS only.
  - After a crash of the server with writes not yet committed, it refuses until you start the server once.
  - A copy of the folder with `cp` while a writer runs is not tested.
- **Threads limit the open stores.** A tenant store holds 8 threads, and the process has one search pool of up to 8 threads for all stores. On a Mac, about 698 tenant stores fit (a computation, not a run). (`crates/server/tests/threads.rs`; F25, F100.)
  - A store with the default options holds 11 threads on a Mac with 10 CPUs (`Options::merge_threads`: a quarter of the CPUs, 4 to 16).
  - One open store takes about 2 MB of memory before any write, and 2 to 15 MB after small writes. Up to 0.4.0: about 7 MB, and 11 to 25 MB. (F222.)
  - The server does not see a pids limit of a Kubernetes pod (`podPidsLimit`). Set `--max-open-tenants` by hand there.
  - How to count the threads: [Memory and threads](operations.md#memory-and-threads).
- **New data is searchable after the next commit.** The store commits 0.5 s after the first write that waits, and the commit takes time too. On a busy Mac, the median wait from an OTLP reply to finding the span was 1,207 ms over 40 sends. The test ran on 2026-12-04 with other builds running. (`results/user-review/searchable-delay.json`, F90; `crates/server/tests/searchable.rs`.)
- **Some repeated texts are stored whole.** A store keeps a repeated piece of a long text once (`--pieces`, on by default). For these texts it does not. What you read stays the same, only the store is larger. (`docs/FINDINGS.md` F168, F173.)
  - a text of about 20 MB or more;
  - the first copy of a text after a start (also after 15 minutes with no write);
  - more than 65,536 pieces in one hour of one trace;
  - a part of the texts when the open traces have over 500,000 spans together (`trace_cache_spans`).
- **A very small store can be larger with pieces:** 1,000 spans of real chats took 29 KB more than with `--pieces off`, 10,000 spans took less. (F173.)

## Queries

- **No SQL, and no query language as text.** Every query is JSON ([queries.md](queries.md)). There are no joins between stores, no user-defined functions, and no sub-queries beyond `and`, `or`, `not` and the span conditions of a trace query. (`crates/core/src/query.rs`.)
- **A filter is at most 32 levels deep; a span at most 64.** Deeper is refused (`400`). (`testdata/query-examples.json`.)
- **Some sums visit every matching span.** Only a sum with a filter on `kind`, `model` and time, grouped by kind, model or whole hours, reads saved sums per hour. ([Query API](../../crates/server/docs/reference.md#query-api), item "groupBy", "Cost".) These visit every matching span:
  - a sum with any other filter (a text, a user, a tag, an attribute);
  - a bucket that is not whole hours;
  - a percentile.
- **A group by attribute** reads, in each part of the store, the spans of every value of that path. A path with very many values is slow. (The same item.)
- **Queries have no budget.** A query takes no place in the server's queue and has no limit of work or memory. A very wide query can hold the server's CPU. ([`SECURITY.md`](../../SECURITY.md), "Not bounded yet".)
- **MCP answers are short.** A tool answers at most 40,000 characters of JSON text. Longer texts are cut and say how much is left out; ids never are. ([Every MCP limit](https://docs.magpiedb.com/guides/mcp#limits); `crates/server/tests/mcp.rs`.)
  - Lists have at most 100 rows (50 traces, 200 groups).
  - One JSON-RPC message per request (no batches), and no SSE stream.
  - OAuth works only as the [browser login](https://docs.magpiedb.com/guides/mcp#log-in-from-the-browser) of a server with `--auth keys --public-url`. Else, an API key in a header.
  - A browser page cannot call it, except from an origin that `--cors-origin` names.
  - Tried with Claude Code 2.1.336 (in a review) and the MCP Inspector CLI; not with Cursor or Codex. The browser login was tried with the official MCP TypeScript client and Chromium only.
- **Exports have no time or size limit**, and each holds one thread of the server while it runs. ([Limits of the server](../../crates/server/docs/reference.md#limits).)
- **Large numbers in JavaScript.** `costNanos` sums above 2^53 lose precision in JavaScript (JSON numbers). (The same section.)

## Text search

From the rules of the engine. Most have a case in [`testdata/query-examples.json`](../../testdata/query-examples.json) (the server, Node and Python tests run them); the others name their source.

- **`contains` and `prefix` cost more with more different words in the store**, not with more text. A piece of one or two letters matches most words, and is slow. (`docs/FINDINGS.md` F38: counts of the words visited; the times are not measured.)
- **A `contains` or `prefix` text of several pieces is refused** (`400`) when its pieces match more than 16,384 different words in one part of the store. Make the first or the last piece longer. One piece alone is not refused. (`crates/core/tests/limit.rs`; `docs/FINDINGS.md` F38.)
- **A word of 256 bytes or more is not in the index** (a long base64 run, for example). It is kept in the stored text, but no text search finds it. Words up to 255 bytes (hashes, ids) are found.
  - A search of only such long words gets `400` (`text has no searchable words`). (`crates/core/src/tokenizer.rs`, `MAX_WORD_BYTES`.)
- **A phrase of 4,096 positions or more is refused** (a position is a word, or a word too long to index between two words). So is a phrase with 64 or more words too long to index in a row between two of its words.
- **Signs and spaces are not in the index.** So `contains` is not a byte-for-byte `LIKE`: `a-b`, `a b` and `a,b` are the same.
- **`text` does not look in error messages**, and `errorText` looks only there.
- **Attribute values have no text search**: an attribute filter is an exact match of a whole value.
- **Some languages are found by pairs of characters:** languages with no spaces (Thai, Lao, Khmer, Burmese) and Korean, which joins endings to words. So `words` and `phrase` do not find one character inside a longer run: `{"words": "반"}` does not find `반갑습니다`, but `contains` does.
  - Chinese and Japanese are found too. 16 languages have a test sentence (`docs/FINDINGS.md` F30).
- **No ranking by relevance.** Lists come by time (newest or oldest first), not by a score of how well a text matches. (The store keeps no field norms.)
- **No search by meaning** (embeddings, vectors). Text search is by words. (`crates/core/src/query.rs`, the type `Text`: `words`, `phrase`, `contains`, `prefix`.)

## Server

- **x64 builds are tested on x64 only by the release workflow.** ([Its run for 0.1.0](https://github.com/magpiedb/magpie/actions/runs/47653823662); [what was checked](../RELEASE.md).)
  - The workflow tested each 0.1.0 archive on its own system (Linux also in CentOS 7), and each image on its own CPU: start, a trace stored and found, the viewer, a restart with the data.
  - By hand, Linux x64 and the amd64 image were run only under emulation, and macOS x64 only with Rosetta 2.
- **The container files ran on one machine only.** The Compose file was run on 2026-12-06 with the image 0.1.0. The Kubernetes file was run on 2026-12-07 on k3s v1.31 (one node, in Docker), not on a cloud cluster. Its volume was writable by all, so `fsGroup` was not tested. ([Docker](../../crates/server/docs/reference.md#docker).)
- **Speed of the server is not measured.** The numbers in the root `README.md` are of the engine (`bench/`), not of the HTTP or gRPC path. ([Limits of the server](../../crates/server/docs/reference.md#limits).)
- **No rate limit**, and no limits per API key. (The same section.)
- **No client certificates (mTLS)**, and a new TLS certificate needs a restart. ([TLS](../../crates/server/docs/reference.md#tls).)
- **One mask policy and one price table for all tenants.** Only the [retention](https://docs.magpiedb.com/operations/data-lifecycle#a-retention-per-tenant) can be set per tenant.
- **Tenants and S3 do not go together.** `--tenants-dir` with `--s3` is refused. ([Limits of S3](../../crates/server/docs/reference.md#limits-of-s3).)
- **A delete and a purge do not touch copies** outside the store folder (backups, exports, S3). A span that arrives after a delete is kept. ([Deletes](operations.md#deletes-for-privacy-and-purge).)
- **Retention gives no fixed time** by which the bytes of a dropped span leave the disk. For that, use a delete and a purge. ([Retention](operations.md#retention).)
- **Masking finds only what a rule matches.** No rule finds names of people. Text with a JSON escape inside a value (`bob\u0040example.com`) is not found. ([Masking](../../crates/server/docs/reference.md#masking).)
  - The time a mask costs on the server is not measured. With 10 rules a load of the engine took 0 to 10% longer (F55).
- **Not stored from OTLP:** span links, `traceState`, flags, dropped counts, scope attributes, schema URLs. OpenTelemetry has no standard name for `tags`: Magpie reads `langfuse.trace.tags`, since 0.2.0. ([Limits of the server](../../crates/server/docs/reference.md#limits).)
- **The GenAI conventions are still in development.** When they change, the mapping gets a new version; spans already stored keep the old one. ([Mapping](../../crates/server/docs/reference.md#mapping-opentelemetry-span---magpie-span).)
- **The viewer is a first look**, not a dashboard: read-only, no saved views, no edits. ([Viewer](https://docs.magpiedb.com/reference/viewer#limits).)
  - Tested in Chromium, Firefox and WebKit (Playwright, headless), not in Safari itself or on a phone.
  - Its summary strip reads the newest 100,000 matching traces and says so when there are more.

### Large requests and a busy server

- **The largest request is 64 MiB** (`--max-body-bytes`, the OTLP spec's default). An SDK's full batch of 512 model calls of 50 KB (26 MB) fits. A larger request gets `413`, which the SDK does not send again: that batch is lost. (F99.)
- **A busy server answers `429`** with `Retry-After: 1` (gRPC `UNAVAILABLE`), when 16 writes run and 64 wait. (F109.)
- **Some clients see no answer.** Over HTTP the server reads the rest of a refused body, so the client gets the `413` or the `429`. It does not read a body that is too long, and closes the connection. ([How a refused body is read](https://docs.magpiedb.com/limits#how-the-server-reads-a-body-that-it-refuses).)
- **Memory under load is measured on one Mac only**, not on Linux (F99):

  | 16 requests at once | memory of the server |
  |---|---|
  | full SDK batches | 1.0 to 1.3 GB |
  | bodies of 64 MiB | 2.0 to 2.7 GB |
  | small requests made to copy a large resource into each span | 5.6 GB: the mapped spans are not in the memory budget |

- **The memory count of a write is an estimate**, not a proof. It was checked against the real decode for the body shapes in `crates/server/tests/budget_alloc.rs`, not on Linux. ([`SECURITY.md`](../../SECURITY.md); F78.)

## S3

- **Tested with MinIO, and once on Amazon S3** from one EC2 machine with an instance role (2026-12-05, F95). ([`docs/S3.md`](../S3.md), sections 5 to 8.)
  - That run: the S3 test list without its fault tests, the writer policy of `docs/S3.md` section 7, and a deployment of 20 minutes.
  - Not run: a renewal of a role's keys, ECS and EKS roles, KMS, a versioned bucket, the real error answers of AWS, a load of days.
  - Not measured: requests per day, memory.
  - The faults of a real service are made on purpose by a test proxy, on MinIO only (F88).
- **While the bucket cannot be reached, nothing limits how far it falls behind.** The writer goes on taking writes; they are on its disk only. The status shows it (`notUploadedForMs`). From the next release, `--s3-ack bucket` answers no write meanwhile. ([operations.md](operations.md#s3).)
- **Not supported on AWS:** directory buckets (S3 Express One Zone), Object Lock with a default retention, access points, a profile or SSO login without exported keys, archive storage classes. ([`docs/S3.md`](../S3.md), section 7.)
- **A lifecycle rule can delete live data:** one that expires current objects under the prefix does. (The same section.)
- **One file of a store in a bucket: at most about 97.6 GiB** (10,000 parts of 10 MiB). ([`docs/S3.md`](../S3.md), section 7.)
- **In a bucket with versioning, a delete and the cleanup leave the old versions**, also of data deleted for privacy, until a lifecycle rule expires them. ([`docs/S3.md`](../S3.md), section 7.)
- **By default, the write log is not in the bucket.** Writes after the last upload live on the writer's disk only. From the next release, `--s3-ack bucket` puts it there. ([What can be lost](../../crates/server/docs/reference.md#what-can-be-lost).)
- **The service must refuse a second create of an object** (`If-None-Match: *`). The server checks it at start. AWS S3 does since August 2024; checked on MinIO, and on Amazon S3 by every writer start of the EC2 run (F95). ([Limits of S3](../../crates/server/docs/reference.md#limits-of-s3).)
- **Big files** (above 10 MiB, a multipart upload) are uploaded by one test, on MinIO and once on Amazon S3 (F95). ([`docs/S3.md`](../S3.md), section 5.)
- **An import writes to a local folder only.** To import into a store in a bucket, stop the writer, import into its folder, start it again. ([Limits of S3](../../crates/server/docs/reference.md#limits-of-s3).)

## Libraries (Rust, Node, Python)

- **Prebuilt for four platforms:** macOS arm64 and x64, Linux x64 and arm64 (glibc 2.17 or newer).
  - Node: Windows and Linux with musl (Alpine) have no prebuilt binary; build from the repo.
  - Python: on another system pip builds the package from its source package, which needs Rust (stable).
- **Platforms.** CI runs on Linux (Ubuntu) for pushes to `main` and for pull requests, and on macOS only when it is started by hand (`.github/workflows/ci.yml`). Windows is not tested.
- **Python:** no asyncio API (use `asyncio.to_thread`), and no wheel for the free-threaded Python build.
- **Mastra:** no store adapter for Mastra is published. Use OpenTelemetry from Mastra ([opentelemetry.md](opentelemetry.md)).

## Sizes and speed: what is measured

All on one laptop (Apple M5, 10 cores, 24 GB), with every answer checked against a known count. Synthetic text unless it says "real".

| what | measured | source |
|---|---|---|
| Disk: 809,982 synthetic spans, 1,132,541,551 bytes of JSON lines (`small`) | a store of 451,769,281 bytes (format 14, pieces off) | `docs/FINDINGS.md` F107, `results/ab-launch-2026-12-06/` (the input size: `raw_bytes` in the same files) |
| Disk: 454,445 real chat spans, 899,301,207 bytes of JSON lines (`real-wildchat`) | a store of 523,526,988 bytes (format 14, pieces off) | F107, the same files |
| Load and queries at 98 GB and 93 GB | see the table of F21 in [`docs/FINDINGS.md`](../FINDINGS.md) | F21 |
| Load of real text, one writer thread | 454,445 chat spans (`real-wildchat`) in 13.7 s. Coding-agent spans (`real-swe-smith`): not measured on format 14. | F107, the same files |

- One machine, one run per number unless the source says more. Runs from two sessions on this laptop differ by 10 to 20% (F21).
- One race against 13 other engines has been run: the same data, the same 8 queries, one AWS machine, every answer checked ([benchmarks](https://docs.magpiedb.com/benchmarks), F105). Magpie wins some rows and loses others there.
  - Its bulk load is 3.5 to 4.6x slower than the fastest there (a development build of 0.1.0). Release 0.2.0 loads 3 to 7 times as fast on that machine type (F155).
  - This guide makes no other claim that Magpie is faster or smaller than another product.
- Known weak spots of the engine are listed in F21 and, at 1 billion spans, in F106 (the load slows as the store grows; the top users by cost take 19 s).
- The race ran a development build of 0.1.0 with `pieces` off, the default then. With pieces on, the default now, Q8 and Q4 were slower there (F105); every other win and loss stays.
