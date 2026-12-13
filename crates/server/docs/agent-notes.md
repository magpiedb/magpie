# crates/server: notes (read in other code, and the long rules of some parts)

Read with `crates/server/AGENTS.md`.

## tonic

- tonic 0.14.9 (read in its source): with `max_connection_age_grace` it closes at age + grace with no GOAWAY (an export in progress gets UNKNOWN); without it, it asks hyper to close gracefully, and hyper never ends a connection that sent half of its HTTP/2 preface. tokio `TcpStream::readable()` can be ready with no byte: use `peek`.

## Setups of the docs (`setup.rs`)

- Run a setup as the docs write it, also its last line before a short script ends. The LangChain docs said `force_flush()`: with `force_flush()` and `shutdown()` a user's LangGraph run stored 0 spans (2026-12-06). LangSmith makes its OTel spans in its own thread after the run: `wait_for_all_tracers()` (from `langchain_core.tracers.langchain`; not in `langsmith` 0.16.8) must come first.
- With `@mastra/core` 1.89.0, get the agent from the workflow step's `mastra`. Calling the agent held outside the step gave two traces, both found by the same prompt. Check that the agent span is a child of the step.

## axum 0.8.9 and matchit 0.8.4 (ANU-129)

- `Router::layer` covers only the routes that are in the router at that moment: a route merged after `Server::http()` has no host, site or key check. A route of an embedding program goes through `Server::with_route`; a rule by path (Basic, the login token, CORS without keys) reads `auth::right_of`, which knows both tables.
- The raw `uri.path()` goes to `matchit`: a fixed segment wins over `{name}` (then it goes back and tries the `{name}`), `/v1/traces//spans` reaches `/v1/traces/{id}/spans` with an empty id, `/v1/traces/` reaches nothing. `{a}/x` and `{b}/y` at one place are fine; `{a}` and `{b}` are a conflict (a panic of `route`).
- A new write path needs nothing for the write door: it asks `Server::no_writes`, as every write does.
- A test that sends writes through `oneshot` in a loop gets its answers with no wait: the tasks keep every thread of the runtime, and no timer runs. Let a thread of its own do what must happen meanwhile (`tests/write_door.rs`).

## Import and bulk loads (ANU-131)

- "An import must write with one indexing thread" (D53) is about the threads of Tantivy (`indexing_threads`). The speed comes from the groups of a bulk load (`crates/core/src/bulk.rs`: each covers one stretch of time) and from `import/ordered.rs` (parse on several threads, results in the order of the input, in a fixed amount of memory; D604). `--memory-mb` is for both passes and the store (`import::store_options`).
- A live server makes no bulk load: open every store of the server with `..magpie_server::store_options()` (D599).

## Logs and metrics

- GenAI log events (ANU-97, `logs.rs`, D385 to 5): `/v1/logs` and the gRPC logs service store the `gen_ai.*` events of a span as ONE new span (`kind` `gen_ai.events`, a child of the named span, id = a hash of the events), and `gen_ai.evaluation.result` as a score. Never read or change the stored span (order of arrival, committed spans). The path is a full write (`signals::store_logs`): place, `budget::protobuf_logs` / `budget::otlp_json`, memory, `genai::check`, `no_writes`, upsert (masking). Logs are decoded (to find the GenAI events); a logs request with no GenAI record opens no store and answers as below. Basic auth (D391) is read only on the two trace routes, never on logs.
- Metrics and logs (`signals.rs`): Magpie stores traces only (and the GenAI events above). `/v1/metrics`, `/v1/logs` and their gRPC services answer the OTLP partial success with EVERY item rejected and a message; never a plain `200` (a `200` must never look like "stored"), never a `404` (the Python SDK logs an error at every export). Metrics are never decoded (the items are counted from the bytes: `signals::count`, `Counted`) and open no store. They keep the doors of a write: the key's write right, the tenant (`Server::tenant_allowed`), the body limit and timeout, a place; not `no_writes`. The binary serves `Server::grpc_routes()` (traces, metrics, logs): a new gRPC service goes there, behind `Server::grpc_body`.

## TLS dates

- TLS dates (D-ur-5, `tls::validity`: a DER reader, no x509 crate): only the server's own certificate (the first of the file) not valid now stops the start (`tls::judge`); any other only warns (`tls::others`; an expired cross-signed copy must not stop a server clients reach). Failed handshakes: `tls::Failures`, one line a minute per port. `tests/tls.rs` sets dates with `openssl ca -startdate/-enddate` (its `sign`), never `openssl x509 -not_before/-not_after` (OpenSSL 3.4 and later only: on Ubuntu 24.04, OpenSSL 3.0.13, all 5 tests failed, 2026-12-06). Checked on OpenSSL 3.0.13, 3.5.5 (Linux; the CI runner has 3.5.5) and 4.0.3 (Homebrew).

## An answer before the body

- An answer before the body (D424): hyper reads no more of a body that nobody reads and closes after the answer, and a client still sending gets a reset. `serve::http` wraps every body (`Watched`) and reads the rest of a dropped one within `--max-body-bytes` and `--body-timeout` from the head, so a new early answer needs nothing. Only the binary has it (`axum::serve` and `oneshot` do not): a test of an early answer to a client that sends its whole body first starts the binary (`tests/early_answer.rs`).

## The upgrade at a start (ANU-118)

- One store, and the writer of a bucket, with `--upgrade auto` (D619, `src/upgrading.rs`): the ports open BEFORE the upgrade and a small desk answers every request with 503 until the server takes the same sockets over. A new route, port or flag of the server needs nothing there. Its texts start with `UPGRADE: ` (`WORD`); `/healthz` leaves the word out. Change together: `dist/healthcheck.sh` and `doctor.rs` read the line "the store is being upgraded".
- An error in a line for a person goes through `upgrading::why` (no "io:", one full stop), and a command through `magpiedb::upgrade::command` or `tenants::command` (quotes).
- With `--s3`: `magpie_s3::prepare` gives `NeedsUpgrade`, `main.rs` upgrades the folder and calls `prepare` again (D629).

## The full copy of a read-only server (`--copy-dir`, ANU-145)

- `Storage::serving` gives the store that answers now (the copy or the bucket): ask it for each request (`blocking`, `/metrics`), never keep it.
- A new field of `copy` in `GET /v1/storage` (`magpie_s3::CopyStatus::json`) goes into `openapi.json`, the README ("S3", "Metrics") and `docs-site/reference/server-s3.mdx` in the same change.
- Tests: `tests/s3/copy.rs` (the server, and a `Reader` in the test process), `tests/s3/sync.rs` (the folder; its kill tests start this test program again with `MAGPIE_S3_SYNC_CHILD`). `S3_SYNC_KILLS=300` for a longer kill run.
