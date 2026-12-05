# Magpie

**A trace store for AI agents.** Full-text search over prompts and replies, whole-trace queries and token/cost sums, in one Rust engine built on [Tantivy](https://github.com/quickwit-oss/tantivy).

[Guide](docs/guide/README.md) · [Quick start](docs/guide/quick-start.md) · [OpenTelemetry](docs/guide/opentelemetry.md) · [Queries](docs/guide/queries.md) · [Limits](docs/guide/limits.md)

> **Status:** in development. Packages and server binaries are not published yet; build from source.

## Features

- **Search** prompts and replies by word, phrase, prefix or part of a word.
- **Whole-trace queries**: conditions on different steps of the same run, for example "a tool failed and model X answered in a later step".
- **Sums** of tokens, cost and scores per model, user or time range.
- **OpenTelemetry in**: OTLP over HTTP (protobuf or JSON) and gRPC, with the GenAI semantic conventions mapped to spans.
- **Private data masked before it is stored**: no file of the store holds the original text (`--mask`, off by default).
- **Embedded or server**: use the `magpiedb` library in Rust, Node.js or Python, or run `magpie-server`. A store is one folder of files.

## Quick start

Requires stable Rust. From release 0.1.0 on, `magpie-server` is also a download for macOS and Linux, and a Docker image ([quick start, "Download"](docs/guide/quick-start.md#download)); release 0.1.0 is not out yet.

```sh
cargo build --release -p magpie-server
target/release/magpie-server --dir ./traces
```

In another terminal, send a sample agent run and open the viewer:

```sh
scripts/send-trace.sh
open http://127.0.0.1:4318/
```

Point any OpenTelemetry SDK at the server:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

Next: [queries](docs/guide/queries.md), the [Rust, Node.js and Python libraries](docs/guide/quick-start.md), and [operations](docs/guide/operations.md) (keys, TLS, tenants, retention, masking, backups) before you expose the server to other machines.

## Where to start

| I want to | Go to |
| --- | --- |
| Run a trace server | [`magpie-server`](crates/server/README.md) |
| Embed the engine | [Rust](docs/guide/quick-start.md#rust) · [Node.js](bindings/node/README.md) · [Python](bindings/python/README.md) |
| Run it in production | [Operations](docs/guide/operations.md) · [Limits](docs/guide/limits.md) · [Security](SECURITY.md) |
| See the measurements | [Findings](docs/FINDINGS.md) · [Benchmark spec](bench/SPEC.md) |
| Contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |

## Performance

Every published number has a source file and an answer checked against a known count; losses are published next to wins. The full record is in [docs/FINDINGS.md](docs/FINDINGS.md). A side-by-side comparison with other engines on the same data will be added here when its checked run is done.

## Limits

- One writer process per store; no replication or automatic failover.
- Sums with a text filter visit every matching span.
- S3 mode is tested on a local MinIO only, not on Amazon S3.

All of them: [docs/guide/limits.md](docs/guide/limits.md).

## License

[Apache-2.0](LICENSE)
