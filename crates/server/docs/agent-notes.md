# crates/server: notes read in other code

Read with `crates/server/AGENTS.md`.

## tonic

- tonic 0.14.9 (read in its source): with `max_connection_age_grace` it closes at age + grace with no GOAWAY (an export in progress gets UNKNOWN); without it, it asks hyper to close gracefully, and hyper never ends a connection that sent half of its HTTP/2 preface. tokio `TcpStream::readable()` can be ready with no byte: use `peek`.

## Setups of the docs (`setup.rs`)

- Run a setup as the docs write it, also its last line before a short script ends. The LangChain docs said `force_flush()`: with `force_flush()` and `shutdown()` a user's LangGraph run stored 0 spans (2026-12-06). LangSmith makes its OTel spans in its own thread after the run: `wait_for_all_tracers()` (from `langchain_core.tracers.langchain`; not in `langsmith` 0.16.8) must come first.
