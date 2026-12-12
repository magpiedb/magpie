# crates/server: `magpie-server`

Read the root `AGENTS.md` first. The API, MCP and the GenAI mapping: `crates/server/README.md`. Commands: `docs/agents/commands.md` in the repo root.

```
crates/server/      magpie-server: OTLP in (HTTP, gRPC), JSON query API out. README.md has the API and the GenAI mapping
```

## Tenants, auth, TLS

- Tenants (D30): one store per tenant in the server, lower-case ids only (macOS file names ignore case). `--tenants-dir` starts only with `--auth keys` (the tenant comes from the API key) or `--auth trusted-header` (the server trusts `x-magpie-tenant`: only behind a proxy or Collector that authenticates the caller) (D34).
- Server auth (D34, `crates/server/src/auth.rs`): every new HTTP route goes into `ROUTES` with its right (a query: read; anything that changes data: write). With keys, an unlisted route answers 500 and does not run. The middleware overwrites `x-magpie-tenant` with the key's tenant; handlers keep reading that header. Never log a key.
- With keys, a path of `ROUTES` with another method answers 405 with `Allow`, before the key check (D-ur-4; it was a 500 that named `auth.rs`).
- `openapi.json` (D418) is edited by hand. A new route, field or status goes into it in the same change: `src/openapi.rs` and `tests/openapi.rs` fail until it does. Its `info.version` follows the version line.
- MCP browser login (D432 to D437, `src/oauth*.rs`, README "Log in from the browser"): routes `Right::Public` (`security: []`), merged only with keys + `--public-url`. A token (`mgpo_`) is read only on `/mcp`. Never put a key, token or code in a URL, a log or an error.
- CORS (`src/cors.rs`, D420 to 6): no layer without `--cors-origin`. It marks an allowed request `cors::Allowed` for `same_site`; with no keys it reads the right in `ROUTES` (only reads pass).
- TLS dates (D-ur-5, `tls::validity`: a DER reader, no x509 crate): only the server's own certificate (the first of the file) not valid now stops the start (`tls::judge`); any other only warns (`tls::others`; an expired cross-signed copy must not stop a server clients reach). Failed handshakes: `tls::Failures`, one line a minute per port. `tests/tls.rs` sets dates with `openssl ca -startdate/-enddate` (its `sign`), never `openssl x509 -not_before/-not_after` (OpenSSL 3.4 and later only: on Ubuntu 24.04, OpenSSL 3.0.13, all 5 tests failed, 2026-12-06). Checked on OpenSSL 3.0.13, 3.5.5 (Linux; the CI runner has 3.5.5) and 4.0.3 (Homebrew).
- Workspace builds have rustls with two crypto providers (ring, and aws-lc-rs from magpie-s3). `tls::load` installs ring as the default; without that, rustls panics at the first handshake. A rustls client refuses a server certificate that is a CA: tests sign a `CA:FALSE` certificate with a test CA (`openssl` command).
- A retention per tenant (ANU-121, `src/tenant_settings.rs`): the operator's file, never a route or an answer. `Tenants::keep` alone says it: every open of a tenant store takes it; an open store gets a new value by `Store::set_retention` (`align`), never a close.
- See `crates/core/AGENTS.md`: threads of an open store.

## The viewer

- Its rules (the build, the stamp, the headers, values as text): `web/viewer/AGENTS.md`.

## Requests from outside (ANU-84, D260 to D264)

- An error never quotes the request (D262, D267), and fails closed: never put a value, a number, a name, a key of an attribute or a header of the client into a message. A typed read of client JSON maps its error with `redact::json`, an error of the engine with `redact::error` (a list of every shape the engine makes: a new `InvalidQuery`/`InvalidSpan` message of the engine shows only "refused" until its shape is added to `redact.rs`). There is no scrubber at the answer points any more. The library (bindings) keeps its full messages, so `tests/examples.rs` maps the shared examples to the server's form (`served`).
- A route that writes: `json_only` (415), and it passes `same_site` (on the whole router; D260). A new route that reads a body takes it through `api::Text` or `Server::body` (body limit and `--body-timeout`), never the `Bytes` extractor: that has no deadline.
- A write takes `admission.enter()` BEFORE it reads its body, counts its decode from the bytes (`budget::protobuf`, `budget::otlp_json` or `budget::json`) and takes `admission.memory(place, cost)` BEFORE it decodes, and moves the `Place` into the blocking closure (D263, D269): dropped with the handler's future, a place would be free while the store still works. A new kind of message in the OTLP schema goes into `budget::Msg::child`, or its lists are not counted, neither for the budget nor for the list cap (`--max-list-items`, D271: per field of each message, the spans of a scope excepted; in OTLP/JSON every array but `resourceSpans[].scopeSpans[].spans`, D273). A new JSON route reads its body through `api::Text` (it checks the cap) or checks `budget::json(..).items` itself. Counts must stay above the readers' memory (D272, D276; `tests/budget_alloc.rs`, a counting allocator, JSON and protobuf): add each new body shape there. serde reads a struct also from an array of its fields: OTLP/JSON refuses an array directly in an array (D275); a new OTLP list key gets its price in `budget::otlp_object` (else the largest). A protobuf field of one message that comes twice is refused (D273): a new such field in `Msg::child` needs `None` as its size.
- gRPC: `Server::grpc` returns `Grpc`, the door (host, content type, cross-site, key, encoding, place, body read and unframed, count, memory) before tonic decodes, and the request deadline. A test serves it with `.add_service(srv.grpc())` or as the binary does (`serve::grpc`, `tests/auth.rs` `serve_grpc`). An OTLP path calls `genai::check` before `genai::spans` (D261), live and import.
- GenAI log events (ANU-97, `logs.rs`, D385 to 5): `/v1/logs` and the gRPC logs service store the `gen_ai.*` events of a span as ONE new span (`kind` `gen_ai.events`, a child of the named span, id = a hash of the events), and `gen_ai.evaluation.result` as a score. Never read or change the stored span (order of arrival, committed spans). The path is a full write (`signals::store_logs`): place, `budget::protobuf_logs` / `budget::otlp_json`, memory, `genai::check`, `no_writes`, upsert (masking). Logs are decoded (to find the GenAI events); a logs request with no GenAI record opens no store and answers as below. Basic auth (D391) is read only on the two trace routes, never on logs.
- Metrics and logs (`signals.rs`): Magpie stores traces only (and the GenAI events above). `/v1/metrics`, `/v1/logs` and their gRPC services answer the OTLP partial success with EVERY item rejected and a message; never a plain `200` (a `200` must never look like "stored"), never a `404` (the Python SDK logs an error at every export). Metrics are never decoded (the items are counted from the bytes: `signals::count`, `Counted`) and open no store. They keep the doors of a write: the key's write right, the tenant (`Server::tenant_allowed`), the body limit and timeout, a place; not `no_writes`. The binary serves `Server::grpc_routes()` (traces, metrics, logs): a new gRPC service goes there, behind `Server::grpc_body`.
- The binary serves HTTP with `serve::http` (hyper's timer and header deadline), not `axum::serve` (no timer), and gRPC with `serve::grpc` (HTTP/2, graceful age, first-request deadline), not tonic's server (D264, D270). Tests may use either.
- An answer before the body (D424): hyper reads no more of a body that nobody reads and closes after the answer, and a client still sending gets a reset. `serve::http` wraps every body (`Watched`) and reads the rest of a dropped one within `--max-body-bytes` and `--body-timeout` from the head, so a new early answer needs nothing. Only the binary has it (`axum::serve` and `oneshot` do not): a test of an early answer to a client that sends its whole body first starts the binary (`tests/early_answer.rs`).
- With no keys on a loopback address (or with no keys and `--allowed-host`) the binary turns on the host check (`with_host_check`, D266, D274; `localhost` and any IP pass): a raw request in a test of the binary sends `host: 127.0.0.1` (or `localhost`), never a made-up name.
- tonic's close of a connection (graceful or not, HTTP/2 preface), read in its source: `crates/server/docs/agent-notes.md`.
- A memory measure of repeated requests can grow because of the macOS allocator alone (F78): read `docs/agents/lessons.md` and `vmmap --summary` before you blame the code.

## A full disk (F98)

- Before you change `local.rs`, the reopen in `tenants.rs` or `/healthz`: `crates/core/docs/agent-storage.md`, "A full disk" (the rules for the owner of a store). Tests: `tests/disk_full.rs` (macOS).

## The upgrade in place (ANU-118, gate C)

- `magpie-server upgrade` (`src/upgrade.rs`) follows `backup.rs`: the folder, not the API; no key. Stdout is one JSON object. Stderr starts with ONE plain line: what happened and what to do now, with the command to copy. Keep that rule for every new answer: a person reads it at night.
- A real upgrade needs a store of an older format: `tests/upgrade.rs` runs those tests only in the build with `--features magpiedb/test-next-format` (its own target folder), on copies of `testdata/stores/v14-*`. In the normal build they print SKIPPED: that is not a pass.
- Tenants never upgrade inside `Tenants::get` (it holds the lock of all tenants while a store opens): `Tenants` keeps `opts.upgrade` at `Never`, and `--upgrade auto` starts the upgrade on a thread of its own, one at a time (`needs_upgrade`). The three answers are fixed texts (`NEEDS_UPGRADE`, `UPGRADING`, `UPGRADE_FAILED`): no path, no number.
- One store, and the writer of a bucket, with `--upgrade auto` (D-U-1, `src/upgrading.rs`): the ports open BEFORE the upgrade and a small desk answers every request with 503 until the server takes the same sockets over. A new route, port or flag of the server needs nothing there. Its texts start with `UPGRADE: ` (`WORD`); `/healthz` leaves the word out. Change together: `dist/healthcheck.sh` and `doctor.rs` read the line "the store is being upgraded".
- An error in a line for a person goes through `upgrading::why` (no "io:", one full stop), and a command through `magpiedb::upgrade::command` or `tenants::command` (quotes).
- With `--s3`: `magpie_s3::prepare` gives `NeedsUpgrade`, `main.rs` upgrades the folder and calls `prepare` again (D-U-11).
- `magpie-server --read-only` is for `--s3` only (also in 0.1.0): no server reads a local store while another process upgrades it.

## Routes and answers

- A local read-only store answers writes with 503 (`store_that_cannot_write_gets_503`). Do not change how `Error::ReadOnly` maps. A read-only server on a bucket answers 405.

## Import

- An import must write with one indexing thread: with more, every file covers the same time (D53).

## Masking

- See `crates/core/docs/agent-storage.md`: masking runs in the core.

- JSON of a client: the rule is in `crates/core/AGENTS.md` ("JSON from outside"). The server is built with the feature `raw_value` of `serde_json` on (axum asks for it; the tests ask for it by themselves, `[dev-dependencies]`), so the reader of `serde_json::Value` takes a reserved key in its own way HERE. Read a JSON text of a client into a `Value` with `magpiedb::internals::plain_json` (`genai.rs` `parse_json`; `import.rs`; `import/langsmith.rs` `value`, for the columns of a run that are JSON text), and a field of a request that must be free JSON with `internals::plain_value` (`api.rs` `score_objects`). A typed read of a text of a client into `Span`, `Score`, a query type or an OTLP request goes through `magpiedb::internals::read_json` (D130): the reader of `serde_json` needs more than 2 MiB of stack for 127 levels of `not` in a debug build, a tokio thread here has 2 MiB, and the debug server stopped (F65). A test here is built with the feature too: compare an answer as TEXT when it can hold such a key (`a_reserved_json_key_is_a_plain_key`).
- OTLP/JSON is read by `otlp_json::read` (D-ur-2, over `internals::read_json_counted`): a value wrong for its field refuses its span, never the request. Never read OTLP/JSON with the serde code of `opentelemetry-proto`: one wrong value failed the whole batch (user review F1). A field that the mapping starts to use goes into its builder in `otlp_json.rs`, judged per span; a field it does not use stays unread. A refused span keeps only its reason (no `Span`; one shared reason for a refused resource or scope, `otlp_json::Refusal`; only the first 10 become text, `genai::Refused`), and an item of a frame or a list that is not an object is no item: so read and mapping stay under `budget::otlp_json` (`tests/budget_alloc.rs` measures both). A frame key twice is `duplicate field`.
- The depth rule of the store (a span 64 levels, a filter 32; D107) is a 400 on a write (`InvalidSpan`), a 400 on a query or a delete with a deeper filter (`InvalidQuery`; `a_filter_nested_too_deep_gets_400`), and a refused line in an import. An OTLP body cannot carry so deep a value: its own readers stop first (`a_value_nested_too_deep_gets_400`); over gRPC that is the code INTERNAL, from tonic-prost, before the service runs. `tests/deep.rs` starts the real binary and sends 127 to 200,000 levels to every door (each route, OTLP HTTP and gRPC, `import`): run it in a DEBUG build too.


## What a person reads in the terminal

- Its sentences are in `src/say.rs` (D592 to D594). A row of the start message is there only when the thing is set. An answer of the query API is `api::Json`, never `axum::Json`: it adds the newline (D589).

## Tests

- A test that starts the binary starts it with `tests/common/mod.rs` `start`: the server binds `127.0.0.1:0` and the test reads both ports from the LAST row of its start message, `Send traces` (`common::ports`). Also read by (change them together): `.github/server-release.sh`, `scripts/`, the two `e2e/`, `bench/launch-proof`. Never choose a port in the test (bind port 0, close, pass it on): another process can take it before the server binds, and the server ends with "Address already in use" (seen on a busy machine; `hardening.rs` `a_port_taken_before_the_bind_does_not_stop_the_start`). MinIO in `tests/s3.rs` gets `--address 127.0.0.1:0` too and names its port in its log (`API: http://127.0.0.1:PORT`, RELEASE.2025-10-15). `scripts/demo.sh` takes a fixed `--port`, so `tests/scripts.rs` tries new ports only when the log shows a taken port (its check, or the server's "Address already in use").
- The release (`.github/server-release.sh`, `crates/server/dist/`) also reads `--version` (`version_check`) and `--http-addr`, `--tls-cert` from `/proc` (`dist/healthcheck.sh`): change them together. The image starts with `dist/entrypoint.sh` (D597).
- `.gitignore` has `data/`: a folder named `data` anywhere is not committed (test samples are in `tests/samples/`).
- How to run a setup of the docs (`setup.rs`; LangChain, LangSmith): `crates/server/docs/agent-notes.md`.
- `docs/guide/` (the user guide): every command on it was run, and each answer is checked. Run them again when a route, a flag or an answer changes (the commands are in the pages; the S3 part needs a MinIO).
