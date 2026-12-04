# Magpie

A trace store for AI agents. One engine does three jobs:

1. **Find text** in prompts and replies, in milliseconds, at any data size.
2. **Query whole traces**: "runs where a tool failed AND model X answered in a different step".
3. **Add up numbers**: tokens and cost per model, user or day.

It runs inside your app like SQLite. Its data is a folder of files that never change after they are written.

## Use it in 5 minutes

Nothing is published yet: build it from this repo (Rust stable).

```sh
cargo build --release -p magpie-server
target/release/magpie-server --dir ./traces      # OTLP on 127.0.0.1:4318 (HTTP) and :4317 (gRPC), the JSON API on :4318
scripts/send-trace.sh                            # one made-up agent run over OTLP
open http://127.0.0.1:4318/                      # a read-only viewer
```

Your agent needs only `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318`. **The guide** has the rest, each command run and each answer checked:

- [Quick start](docs/guide/quick-start.md): the server, and the library in Rust, Node and Python.
- [OpenTelemetry](docs/guide/opentelemetry.md): send traces from any app or framework.
- [Queries](docs/guide/queries.md): every kind of question, with real answers.
- [Operations](docs/guide/operations.md): keys, TLS, tenants, retention, deletes, masking, import, backup, S3, upgrades.
- [Limits](docs/guide/limits.md): what it does not do yet.

A demo on sample data in one command: `node bench/gen.mjs dev && scripts/demo.sh` (Ctrl-C stops it and deletes its store; needs Node 24). The 10-minute demo script for a company: [docs/DEMO.md](docs/DEMO.md).

The viewer on that demo data: a search, the numbers of the matching traces, and one trace with its span tree and the messages of a model call. Light or dark, as your system ([the guide, "The viewer"](docs/guide/quick-start.md#the-viewer)).

![The Magpie viewer: the trace list with a search for "refund", its summary strip and the first match of each trace marked yellow](docs/img/viewer-list.webp)
![The Magpie viewer in dark: one trace with a failed tool call, its span tree on a timeline, and the model call with every "refund" marked](docs/img/viewer-trace.webp)

![Magpie system design: four ways to use one engine, and where its files live](docs/img/overview.svg)

Inside the engine (write path, files on disk, read path): [docs/img/engine.svg](docs/img/engine.svg).

> **Status: in development. Not released.** The Rust core works and is measured. A Node package (`bindings/node`) and a server (`crates/server`, OpenTelemetry in, JSON queries out, a read-only web viewer) are built and tested, but not published. S3 storage is a mode of the server that is tested on a local MinIO only, not on real S3 (`docs/S3.md`). See [docs/PRODUCT.md](docs/PRODUCT.md) for the plan and what is done.

**Try it:** [the guide](docs/guide/README.md). Security: [SECURITY.md](SECURITY.md).

## Why

Agent traces are big text (prompts of 1 KB to several MB) in a tree of steps. The tools people use today are good at one or two of the three jobs. We measured 15 of them on the same data with checked answers: [docs/FINDINGS.md](docs/FINDINGS.md).

## Numbers so far

One laptop (Apple M5, 10 cores, 24 GB). Every answer checked against a known count. Details and limits: FINDINGS F21 (synthetic text) and F19 (real text).

| | 3.9 million spans of 25 KB (98 GB) | 100 million spans of 1 KB (93 GB) |
|---|---|---|
| Load (8 writer threads) | 555 s, 169 MB/s | 956 s, 104,600 spans/s |
| Count spans with a phrase | 0.14 ms | 0.54 ms |
| Fetch one trace | 0.02 ms | 0.02 ms |
| Newest 50 traces of a user | 0.92 ms | 1.4 ms |
| Cross-span query, newest 50 | 1.1 ms | 2.7 ms |
| Newest 50 traces that contain a word | 2.0 ms | 18 ms |
| Tokens per model, last 7 days | 0.19 ms | 0.17 ms |
| Mixed queries, 8 threads | 6,246 per second | 620 per second |

One writer thread, real prompt data (F19): 341,370 coding-agent spans load in 9.8 s (122 MB/s); 454,445 chat spans in 12.8 s.

Known weak spots are listed in F21. They are not hidden: with big spans the mixed queries are 12% slower than before the last load fix (ANU-36), and sums with a text filter still visit every matching span.

## Use (Rust, from this repo)

The Rust library, with a tested example: [docs/guide/quick-start.md, "Rust"](docs/guide/quick-start.md#rust).

## Repo

| path | what |
|---|---|
| `crates/core/` | the engine |
| `crates/server/` | `magpie-server`: OTLP in (HTTP, gRPC), JSON query API out |
| `crates/s3/` | S3 storage for the server: upload after commits, start from the bucket, read-only servers with a cache, one writer, cleanup. Tested on a local MinIO only |
| `bindings/node/` | the Node.js package (napi-rs) |
| `bench/` | the benchmark: 8 queries with known answers, one harness per engine, the scale test, and real prompt data (`bench/real`) |
| `stress/` | crash, concurrency, update and long-run tests |
| `scripts/` | `demo.sh` (a demo on sample data in one command), `send-trace.sh` (made-up agent runs over OTLP) |
| `results/` | raw result files; [results/TABLES.md](results/TABLES.md) is the summary |
| `docs/` | [guide/](docs/guide/README.md) the user guide · [PRODUCT.md](docs/PRODUCT.md) plan and status · [PLAN.md](docs/PLAN.md) engine decisions · [FINDINGS.md](docs/FINDINGS.md) every measurement |
| `AGENTS.md` | rules for contributors and AI agents |

## Build and test

Needs Rust (stable) and Node 24. The other-engine harnesses also need pnpm and Docker.

```sh
cargo test --release -p magpiedb -- --test-threads=4   # unit, smoke and model tests (about 1.5 min)
node bench/gen.mjs dev                   # make the small test data (3 MB)
bench/magpie/run.sh dev zstd             # the 8 checked queries through the engine
bench/magpie/run.sh dev zstd live        # same, written like live agents write: every span twice, late scores
```

Bigger runs (`small` 1.1 GB, `heavy` 4.8 GB, the scale test, the other engines) are described in [bench/SPEC.md](bench/SPEC.md) and [bench/scale/README.md](bench/scale/README.md). Do not run two timed runs at the same time: the numbers will be wrong.

## License

Apache-2.0 ([LICENSE](LICENSE)). You may use, change and ship Magpie, also in paid products, if you keep the license and copyright notices.
