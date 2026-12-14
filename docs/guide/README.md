# The Magpie guide

Magpie is a store for the traces of AI agents: full-text search over every prompt and answer, questions about whole traces, and sums, in one engine. It runs inside your app (Rust, Node, Python), or as a server that takes OpenTelemetry.

Read the pages in this order:

| page | what it tells you |
|---|---|
| [quick-start.md](quick-start.md) | Get the server (a download, the Docker image or a build), start it, send a trace, ask questions. Or use the library in Rust, Node or Python. 5 minutes. |
| [opentelemetry.md](opentelemetry.md) | Send traces from any app or framework over OTLP (HTTP and gRPC). What Magpie keeps of a span. |
| [queries.md](queries.md) | Every kind of question, each with a real answer: text, filters with AND/OR/NOT, whole traces, sums, time series, percentiles, sessions, scores, pages, export. |
| [operations.md](operations.md) | Run it for a company: API keys, TLS, tenants, retention, deletes, masking, import, backup, S3, durability, upgrades, errors, memory. |
| [limits.md](limits.md) | What it does not do yet, each with its source. |
| [log-sink.md](log-sink.md) | Rust library only: a copy of every write-log record in a second place (a second disk, another zone, your own bucket) before a write returns. |

How these pages were checked:

- Every command and every answer on them was run on 2026-12-04 on one Mac (macOS, Apple silicon), from the code of `main`.
- The download, the image and the package installs of quick-start.md were run on 2026-12-06 against the published release 0.1.0.
- The fixes of the second customer test were checked on 2026-12-07 against the release 0.1.0.
- The S3 part ran against a local MinIO, not Amazon S3.
- A page says where a part was not run.

More:

- The full reference of every server flag and route: [`crates/server/docs/reference.md`](../../crates/server/docs/reference.md).
- The Node and Python packages: [Node.js reference](https://docs.magpiedb.com/libraries/node), [Python reference](https://docs.magpiedb.com/libraries/python).
- A 10-minute demo for a call with a company: [`docs/DEMO.md`](../DEMO.md).
- Security, and how to report a problem: [`SECURITY.md`](../../SECURITY.md).
- Every measurement, with its limits: [`docs/FINDINGS.md`](../FINDINGS.md).
