# crates/server: `magpie-server`

Read the root `AGENTS.md` first. The API and the GenAI mapping: `crates/server/README.md`. Commands: `docs/agents/commands.md` in the repo root.

```
crates/server/      magpie-server: OTLP in (HTTP, gRPC), JSON query API out. README.md has the API and the GenAI mapping
```

## Tenants, auth, TLS

- Tenants (D30): one store per tenant in the server, lower-case ids only (macOS file names ignore case). `--tenants-dir` starts only with `--auth keys` (the tenant comes from the API key) or `--auth trusted-header` (the server trusts `x-magpie-tenant`: only behind a proxy or Collector that authenticates the caller) (D34).
- Server auth (D34, `crates/server/src/auth.rs`): every new HTTP route goes into `ROUTES` with its right (a query: read; anything that changes data: write). With keys, an unlisted route answers 500 and does not run. The middleware overwrites `x-magpie-tenant` with the key's tenant; handlers keep reading that header. Never log a key.
- Workspace builds have rustls with two crypto providers (ring, and aws-lc-rs from magpie-s3). `tls::load` installs ring as the default; without that, rustls panics at the first handshake. A rustls client refuses a server certificate that is a CA: tests sign a `CA:FALSE` certificate with a test CA (`openssl` command).
- See `crates/core/AGENTS.md`: threads of an open store.

## Routes and answers

- A local read-only store answers writes with 503 (`store_that_cannot_write_gets_503`). Do not change how `Error::ReadOnly` maps. A read-only server on a bucket answers 405.

## Import

- An import must write with one indexing thread: with more, every file covers the same time (D53).

## Masking

- See `crates/core/docs/agent-storage.md`: masking runs in the core.

## Tests

- `.gitignore` has `data/`: a folder named `data` anywhere is not committed (test samples are in `tests/samples/`).
- `docs/QUICKSTART.md`: every command on it was run. Run them again when a route or an answer changes.
