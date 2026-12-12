# crates/server: notes read in other code

Read with `crates/server/AGENTS.md`.

## tonic

- tonic 0.14.9 (read in its source): with `max_connection_age_grace` it closes at age + grace with no GOAWAY (an export in progress gets UNKNOWN); without it, it asks hyper to close gracefully, and hyper never ends a connection that sent half of its HTTP/2 preface. tokio `TcpStream::readable()` can be ready with no byte: use `peek`.

## Setups of the docs (`setup.rs`)

- Run a setup as the docs write it, also its last line before a short script ends. The LangChain docs said `force_flush()`: with `force_flush()` and `shutdown()` a user's LangGraph run stored 0 spans (2026-12-06). LangSmith makes its OTel spans in its own thread after the run: `wait_for_all_tracers()` (from `langchain_core.tracers.langchain`; not in `langsmith` 0.16.8) must come first.

## axum 0.8.9 and matchit 0.8.4 (ANU-129)

- `Router::layer` covers only the routes that are in the router at that moment: a route merged after `Server::http()` has no host, site or key check. A route of an embedding program goes through `Server::with_route`; a rule by path (Basic, the login token, CORS without keys) reads `auth::right_of`, which knows both tables.
- The raw `uri.path()` goes to `matchit`: a fixed segment wins over `{name}` (then it goes back and tries the `{name}`), `/v1/traces//spans` reaches `/v1/traces/{id}/spans` with an empty id, `/v1/traces/` reaches nothing. `{a}/x` and `{b}/y` at one place are fine; `{a}` and `{b}` are a conflict (a panic of `route`).
- A new write path needs nothing for the write door: it asks `Server::no_writes`, as every write does.
- A test that sends writes through `oneshot` in a loop gets its answers with no wait: the tasks keep every thread of the runtime, and no timer runs. Let a thread of its own do what must happen meanwhile (`tests/write_door.rs`).

## Import and bulk loads (ANU-131)

- "An import must write with one indexing thread" (D53) is about the threads of Tantivy (`indexing_threads`). The speed comes from the groups of a bulk load (`crates/core/src/bulk.rs`: each covers one stretch of time) and from `import/ordered.rs` (parse on several threads, results in the order of the input, in a fixed amount of memory; D-G-7). `--memory-mb` is for both passes and the store (`import::store_options`).
- A live server makes no bulk load: open every store of the server with `..magpie_server::store_options()` (D-G-2).
