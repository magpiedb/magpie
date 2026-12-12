# Changelog

One version line for every package of a release: the Rust crate `magpiedb`, the npm package `magpiedb` (and its `magpiedb-<platform>` packages), the PyPI package `magpiedb`, and `magpie-server`. How to make a release: [docs/RELEASE.md](docs/RELEASE.md).

## Unreleased

### The engine (`magpiedb`, Rust crate)

- The log sink (`Options::log_sink`): `LogSink::ready_at` lets a sink with a rate limit (for example one object in a bucket every 250 ms) say when it can take its next `keep` call. The store waits for that moment, at most 1 s (`MAX_SINK_READY_WAIT`), before it takes the records that wait, so the records that come meanwhile go in the same call and a write waits about one wait of the sink, not two. `close` and the drop of the store do not wait for it. The default (`None`) changes nothing (ANU-128).
- A backup of a running store: `magpiedb::backup(from, to)` and `Store::backup(to)` copy the last commit into a new folder while a writer runs, in this process or another, and change nothing in the store folder. The copy is a store of its own. A full disk is a `DISK_FULL:` error and leaves no copy; a backup that is killed leaves the file `backup-unfinished`, and every open refuses that folder. Linux and macOS only (ANU-114).
- Run diff: `Store::diff_traces(&DiffQuery)` lines up two runs (trace ids) step by step, in tree order: pairs, steps only in one run, what differs at each pair (name, tool, model, input, output, error, much more time, tokens or cost), and the first step where the runs differ, with the reason in words. Ids and times in texts do not count as a difference; time, tokens and cost count from 2 times and a floor (thresholds you can set). At most 2,000 steps per run, with a `truncated` flag. In the Node package `diffTraces`, in the Python package `diff_traces` (ANU-110).
- Run diff: `Store::diff_traces(&DiffQuery)` lines up two runs (trace ids) step by step, in tree order: pairs, steps only in one run, what differs at each pair (name, tool, model, input, output, error, much more time, tokens or cost), and the first step where the runs differ, with the reason in words. Ids and times in texts do not count as a difference; time, tokens and cost count from 2 times and a floor (thresholds you can set). Steps that ran in parallel are paired by what they are, not by their order. At most 2,000 steps per run, with a `truncated` flag; the reason of the first difference then says that a run was cut. In the Node package `diffTraces`, in the Python package `diff_traces` (ANU-110).
- Step search: `TraceQuery::steps` finds runs by what happened, in order ("said refund, then called `issue_refund`, then it failed"), with relations (`after`, `before`, `childOf`, `parentOf`, `descendantOf`, `ancestorOf`), `same`, `count` and `none`; the answer names the spans of each step (`stepSpans`) (ANU-109).
- Rust: `..Default::default()` of `SearchQuery`, `TraceQuery` and `SessionQuery` gives `limit: 50`. Before, it gave `limit: 0` and the query returned no rows (ANU-93).
- Sums by a field with many values ("top users by cost" over a million users) take a table by term number in each segment and merge the groups of all segments on many threads, cut by key; the answers are the same. The top 10 of 1,000,000 users by cost at 100 M spans: 2,639 ms before, 384 ms now (one AWS machine, synthetic data, `docs/FINDINGS.md` F118) (ANU-53).
- `Options::merge_threads`: the merge threads of a store's span index (none set: a quarter of the CPUs, 4 to 16; the traces index half of it). Before, Tantivy's 4 on any machine. At 100 M spans the load was not faster with more of them (F119) (ANU-91).
- One search pool for the whole process (up to 8 threads), shared by every open store; before, each store had its own (ANU-51).
- A store that closes frees its folder at once, also while a child process of the program still has copies of its files (any child, from its start until it runs its program; a fork with no `exec`, such as a worker of Python's `multiprocessing`, until it ends). Before, the next open of that store in the same program could be refused, "another writer has this store open", until the child let go. Seen in CI: a tenant store of magpie-server closed and opened again while a test of the same process ran `openssl`. The server itself starts no child process; the Node and Python packages run in programs that may.

### `magpie-server`

- `POST /v1/traces/stats`: each bucket also has the sums of its traces, `inputTokens`, `outputTokens` and `costNanos`. Every read trace is in exactly one bucket, so the buckets add up to the numbers of the answer (ANU-115, D507).
- `POST /v1/traces/diff` (read right) and the MCP tool `diff_traces`: two runs lined up step by step, and the first step where they differ ("it worked yesterday, it fails today, why?"). A trace with no span is a `404`. The MCP answer has a `note` when a run was cut at `maxSteps`. The prompt `why_did_this_run_fail` now ends with a run of the same agent that worked and a diff of the two (ANU-110).
- A request refused from its head over HTTP/1.1 (a wrong, unknown or expired key, a key without the right, another tenant, a cross-site page, a content type, an unknown path, a wrong method) now reaches a client that sends its whole body before it reads the answer (such as Python's `urllib`): the server reads the rest of the body and drops it, at most `--max-body-bytes` and within `--body-timeout`. Before, such a client got `Connection reset by peer` or `Broken pipe` and never the `401` (10 of 10 at 1, 4 and 20 MB): a user with an expired key saw a network error, not "this API key expired" (ANU-113).
- `magpie-server backup --dir <store> --to <new folder>` copies a store while the server runs on it and takes writes; `--tenants-dir` copies every tenant, `--tenant` one. The copy opens with `magpie-server --dir <copy>`. After a crash of the server with writes not yet committed, it copies nothing until the server has started on the store once. It reads the folder and needs no API key. Before, the only ways were an export and an import, or a copy of the folder with the server stopped (ANU-114).
- `POST /v1/traces/find` and the MCP tools `find_traces` and `query` take `steps` (step search), and a wrong step query gets a `400` that says why (ANU-109).
- A tenant store holds 8 threads (it held 21 on a machine with 8 or more CPUs), and the search pool counts once: on a Mac about 698 tenant stores fit the thread limit, 266 before (ANU-51).
- The viewer searches as you type: the list follows the search box after a pause of 0.3 s, with no Enter. The last word counts as the start of a word when it ends in 3 or more letters, so `kett` finds `kettle` (as the "prefix last" of Algolia and Meilisearch); with Enter too. Put a word in quotes for the whole word only (`"kett"`). Enter still searches at once. A run of typing is one step of Back (D-ui-10).
- The viewer's trace list shows where a trace matches: when the match is not in the trace's first input or output, the row shows the first step that matches, by its name, with the words around the match marked yellow (D-ui-11). Before, the row showed the first message with no mark.
- `POST /v1/scores` on a full disk answers `503` with `Retry-After: 1`, as a span write and as the docs say. Before, it was a `500`, so an eval job that sends again on `503` could drop its scores (customer test of 0.1.0, round 2).
- `magpie-server setup`, Vercel AI SDK: the code keeps the Node SDK in a variable and ends with `await sdk.shutdown()`. Before, a short script stored nothing (2 of 2 runs, customer test of 0.1.0). The note for AI SDK 5 and 6 (no `registerTelemetry` in `ai`) names `experimental_telemetry: { isEnabled: true }` and no longer reads as if the project had AI SDK 5.
- `magpie-server doctor` on a system with no CA certificates (a slim container such as `debian:bookworm-slim`): an `http://` URL gets its five checks, and an `https://` URL with no `--ca` fails the `server` check with its fix (install `ca-certificates`, or give `--ca`), exit code 1. Before, every run ended with `No CA certificates were loaded from the system` and exit code 2, the code of wrong flags (customer test of 0.1.0, 3 of 3 on Linux).
- `GET /metrics` for Prometheus: health, store size, the free space of the volume, writes refused and waiting, request counts and times by route, tenant stores open, threads and their limit (ANU-106). With keys it needs a read key; with tenants, and for a scraper with no key, it is served only on the new `--metrics-addr` (D399). The text holds no tenant id, key or span text.
- A Helm chart, `deploy/helm/magpie-server`: one pod with a volume, API keys and TLS from Secrets, tenants, and an optional `ServiceMonitor` (ANU-106, `docs-site/operations/kubernetes.mdx`). It runs the image 0.1.0; its metrics need the next image.
- A Grafana dashboard for these metrics, `deploy/grafana/magpie-server.json` (ANU-106).
- `magpie-server demo --dir <dir>` refuses a store that has real traces and never had the samples, and writes nothing. Before, it added its made-up runs to them, and to their sums of cost and tokens. A demo store keeps the traces sent to it when the demo runs again (ANU-95).
- The data folder `magpie` that the server makes for its default store is for the user alone (mode 700): traces hold prompts (ANU-95).
- `GET /v1/openapi.json`: an OpenAPI 3.1 document of every route of the HTTP port (bodies, answers, errors, the right of each route), also in the repo as `crates/server/openapi.json`. Make TypeScript types with `npx openapi-typescript@7.13.0`. With keys it needs a read key. Tests check that it names every route and that real answers fit it.
- `--cors-origin <origin>` (again for more): a web app on that exact origin may call the HTTP API from the browser, with the key its code sends. Off by default (no CORS header at all), never `*`, never cookies. With no keys it needs `--cors-allow-no-keys`, and those origins may then only read. Guide: "Build your own UI on Magpie".
- S3 writer: two servers that start on one prefix at the same time no longer take the store from each other. A start that sees another writer take the store while it downloads stops and says so; its download stays, and the next start on that folder fetches only what is new. Before, with `--s3-take-over`, the second start took the store from the first one a moment after it began to serve. In the library `magpie-s3`: `WriterOptions::before_claim`, a check of your own that `prepare` asks right before each claim, and `refuse_a_newer_epoch` (ANU-130).

- The MCP browser login (ANU-116): with `--auth keys --public-url https://magpie.example.com`, an AI agent (Claude Code, Codex, Cursor, VS Code) connects to `/mcp` by its URL alone, with no key in its config. The `401` of `/mcp` points to the OAuth metadata (RFC 9728); the agent registers itself, opens a Magpie consent page in the browser, and a person approves it once with a read API key or a one-time login code (`magpie-server mcp login-code`). The agent gets its own token: read-only, one tenant, only for `/mcp`, 1 hour, with a refresh token of 30 days that changes at each use. `magpie-server mcp logins` lists the logins and `mcp revoke` takes them back; removing the approving key from the key file ends its logins. The logins are kept as hashes in `mcp-logins.json` next to the key file (or `--logins-file`). With no keys, or keys and no `--public-url`, nothing changes.

### Grafana data source (`integrations/grafana-datasource`)

- The number tiles of the three dashboards stay dark: only the number takes the alert colour, and a tile whose number is a sum of bars (runs, failed runs, tokens, cost) has a thin line of those bars under it (at most 25 bars: a stats query takes the panel's Max data points as its most bars when it is under 48). A rate, a percentile or a ratio has no line. The name and the number are at the top left of the tile and the line under them; the header of a tile shows on hover (ANU-115, D505 to D511).
- A Grafana data source plugin, `magpiedb-magpie-datasource` (ANU-115): search spans (logs in Explore, each row links to its trace), a trace table with cost, tokens and errors, a trace in Grafana's waterfall, metrics over time split by model or an attribute (time series panels and alert rules), stats for stat panels, template variables, a code mode, and three dashboards: "Magpie — Overview" (health), "Magpie — Cost" (spend, per run, per 1k tokens, against yesterday, by model and by agent, the most expensive runs) and "Magpie — On-call" (the last 15 minutes, failed runs with their failed step and error, failures by step, the slowest steps). It runs queries in Grafana's backend, so the API key stays there. In an alert rule each series is one value for the rule's whole time range, so the default rule (failed spans, last 10 minutes, Reduce Last, above 0) fires on a failure. Grafana 12.3.0 or newer, `magpie-server` 0.1.0 or newer (the search words box needs the next release). Not signed yet: load it unsigned (`docs-site/guides/grafana.mdx`).

### Install script (`scripts/install.sh`)

- The script is one function, called on its last line: a download cut in the middle runs nothing (ANU-95).
- Linux: the script asks for the glibc version (`getconf GNU_LIBC_VERSION`, else `ldd --version`) and needs 2.17 or newer; with neither tool it says it cannot tell and goes on. Before, a glibc system with musl installed too was refused as Alpine, and a glibc older than 2.17 got a program that could not run (ANU-95).
- When another `magpie-server` comes first on the `PATH` (an older install), the script names it and its version, and gives the full path of the new one. Folders are compared by their real paths (a `/` at the end, a link) (ANU-95).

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
- Store format 14. The word lists and word places (`.idx`, `.pos`) are packed in blocks of 16 KiB (zstd level 1, a checksum for each block): a store is about 9% smaller, with the same answers; a damaged block is an error, never another answer. On macOS a new segment file gives back the disk blocks that the file system kept past its end (about 35 MB less allocated disk on a store of 500 MB). Every open reads the compatibility number of the store (`store.json` and the commit payloads) and refuses another number before it changes a byte.

- Tenants and threads (ANU-88): an open store holds 14 to 21 threads (13 and one for each CPU up to 8), and the system limits them (macOS 6,144 per process; the pids limit of a container). The server reads the limit, warns at its start when `--max-open-tenants` does not fit, keeps a reserve, and answers `503` `THREADS` with `Retry-After: 1` before the threads run out (no folder is made for a new tenant). A store whose commit got no thread is opened again at the next request for its tenant, also under steady load, and a stop with such a store exits 0. Every `503` over HTTP has `Retry-After: 1`.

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
- `magpie-server doctor`: checks a running server (it answers, the API key, the version, one test span sent and found again) and prints the fix for each check that fails; `--json` for agents. `magpie-server setup`: finds the framework of a project and prints the install line, the environment variables and the code; it writes no file. `GET /v1/version` (read right).
- Tenants (one store each), API keys with read and write rights, TLS, a read-only web viewer, masking, price tables, retention, and `import` of old traces (Magpie JSON, OTLP, LangSmith).
- Request limits that take an OpenTelemetry SDK's full batch (ANU-87): the largest request is 64 MiB by default, the default that the OTLP spec recommends (it was 16 MiB). So 512 model calls of 50 KB in one export (about 26 MB) are stored over HTTP and gRPC, where before every such batch got `413` and the SDK dropped it. `--max-mapped-bytes` is 2 times the body limit by default (it was 4 times): with your own `--max-body-bytes`, set it if you need more. Over HTTP, a body over the limit (by at most 64 MiB) is read to its end, so the client gets the `413` and not a broken connection.
- GenAI mapping 3: the server also reads the text that agent frameworks send in their own fields, so a search finds it: Claude Code and the Claude Agent SDK (`user_prompt`, the `tool.output` event), the agent span of Pydantic AI (`pydantic_ai.all_messages`, `final_result`), the events of LlamaIndex's own OpenTelemetry package (`LLMChatStartEvent` and others), and more (the mapping table in `crates/server/README.md`). Tokens stay on the model calls, so a sum over a trace counts them once (F110).
- OTLP metrics and logs (`/v1/metrics`, `/v1/logs` and their gRPC services) get an OTLP partial success with every item rejected, and are not stored; before, they got `404`, and an SDK that sends metrics (OpenLIT) logged an error at every export. The same checks as for traces: keys, tenants, limits and `BUSY` (F110).
- `magpie-server setup` and the docs: LangChain and LangGraph call `wait_for_all_tracers()` before `force_flush()` (without it a short script stored no span); LlamaIndex (OpenInference, or its own package); the Claude Agent SDK.
- A busy server's `429` (`BUSY`) reaches its client over HTTP: the refused body is read and dropped (at most `--max-body-bytes`, within `--body-timeout`), so the client gets the `429` and not a broken connection.
- S3 mode (a writer uploads its commits; read-only servers read through a local cache). Tested on MinIO and on real Amazon S3: the S3 tests on a real bucket, and one EC2 machine run as a company runs it (`docs/FINDINGS.md`, F94 and F95). The faults of a real service (an answer that is lost after the write, `503`, a slow bucket) are also made on purpose in the tests. The status says how far the bucket is behind the local store and counts every request to the service; an error of the service shows its kind, status and code, never a URL or a key id. What to set up on AWS: `docs/S3.md`, section 7.

### Docs

- <https://docs.magpiedb.com>: the quick start, guides for OpenTelemetry, queries and MCP, the reference, and a page that sets up tracing with a coding agent. An agent skill to query traces: `npx skills add https://docs.magpiedb.com`.

### Limits

- No prebuilt binary for Windows or for Linux with musl (Alpine).
- Every measurement in `docs/FINDINGS.md` is from one machine; its limits are written next to each result.
