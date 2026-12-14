# Magpie

**A trace store for AI agents.** Full-text search over prompts and replies, whole-trace queries and token/cost sums, in one Rust engine built on [Tantivy](https://github.com/quickwit-oss/tantivy).

**[Docs](https://docs.magpiedb.com)** · [Quick start](https://docs.magpiedb.com/quickstart) · [OpenTelemetry](https://docs.magpiedb.com/guides/opentelemetry) · [Queries](https://docs.magpiedb.com/queries/overview) · [Limits](https://docs.magpiedb.com/limits) · [Website](https://magpiedb.com)

> **Status:** release 0.2.0. Read the [limits](docs/guide/limits.md) before you use it in production.

## Features

- **Search** prompts and replies by word, phrase, prefix or part of a word.
- **Whole-trace queries**: conditions on different steps of the same run, for example "a tool failed, and model X answered in the same run". You can also ask for steps in order, such as a failed tool call followed by a model reply.
- **Sums** of tokens, cost and scores per model, user or time range.
- **OpenTelemetry in**: OTLP over HTTP (protobuf or JSON) and gRPC, with the GenAI semantic conventions mapped to spans.
- **Private data masked before it is stored**: no file of the store holds the original text (`--mask`, off by default).
- **Embedded or server**: use the `magpiedb` library in Rust, Node.js or Python, or run `magpie-server`. A store is one folder of files.

## Quick start

On macOS or Linux, install the server and start it:

```sh
curl -fsSL https://magpiedb.com/install.sh | sh
```

If the installer prints an `export PATH` line, run it in this terminal. Then start the server:

```sh
magpie-server --dir traces
```

In a second terminal, send a made-up agent run:

```sh
curl -fsSL https://magpiedb.com/sample.sh | bash
```

Open <http://127.0.0.1:4318> and search for `refund`.

Your own app needs no address and no key on the same machine, because Magpie listens on the standard OpenTelemetry ports. For a Python app that calls the OpenAI SDK:

```sh
pip install openinference-instrumentation-openai opentelemetry-distro opentelemetry-exporter-otlp
opentelemetry-instrument python app.py
```

Other SDKs and agent frameworks: [OpenTelemetry](https://docs.magpiedb.com/guides/opentelemetry). Docker, a download by hand, a build from source: [Install](https://docs.magpiedb.com/install).

**No server:** the library runs inside your app, like SQLite. `pip install magpiedb`, `npm install magpiedb` or `cargo add magpiedb` ([quick start](https://docs.magpiedb.com/library-quickstart)).

Read [operations](docs/guide/operations.md) (keys, TLS, tenants, retention, masking, backups) before you open the server to other machines.

## Where to start

| I want to | Go to |
| --- | --- |
| Run a trace server | [`magpie-server`](crates/server/README.md) |
| Embed the engine | [Rust](docs/guide/quick-start.md#rust) · [Node.js](bindings/node/README.md) · [Python](bindings/python/README.md) |
| Run it in production | [Operations](docs/guide/operations.md) · [Limits](docs/guide/limits.md) · [Security](SECURITY.md) |
| See the measurements | [Findings](docs/FINDINGS.md) · [Benchmark spec](bench/SPEC.md) |
| Contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |

## Performance

Every published number has a source file and an answer checked against a known count; losses are published next to wins. The full record is in [docs/FINDINGS.md](docs/FINDINGS.md).

### Against 13 other engines (one AWS machine, 2026-12-05)

The same data and the same 8 queries for Magpie and 13 other engines, one engine at a time, every answer checked.

| Setup | |
|---|---|
| Engines | SQLite, DuckDB, Tantivy, LanceDB, chDB, ClickHouse, Quickwit, GreptimeDB, Postgres, ParadeDB, Elasticsearch, OpenObserve, Doris |
| Settings | the best settings its own docs give for its version, with result caches off; Magpie: the default store (pieces off) |
| Machine | one AWS m7gd.4xlarge (16 vCPU Graviton3, 64 GiB, local NVMe, Linux), nothing else running |
| Caps | server engines in a container with 6 GiB and 8 CPUs each; engines that run inside the app (Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB) had no cap |
| Data | `small` (809,982 spans, 1.13 GB of made-up text), `real-wildchat` (454,445 spans, 0.90 GB of real chats), `heavy` (126,502 large spans, 4.76 GB of made-up text that repeats inside a trace) |

All the tables, every engine and every limit: [results/TABLES.md](results/TABLES.md). The run: [docs/FINDINGS.md](docs/FINDINGS.md), F105.

**Disk** (MB = 10^6 bytes, live files of the store at rest; lower is better). Only an exact size counts as a win.

| data set | Magpie | Magpie, pieces on (option, off by default) | smallest other engine (exact size) | Magpie |
|---|---:|---:|---|---|
| `small` | 451.7 | 463.7 | Quickwit 472.5 | **4% smaller** |
| `heavy` | 1,623.7 | 1,012.3 | Quickwit 1,958.2 | **17% smaller** (pieces on: 48% smaller) |
| `real-wildchat` | 523.5 | 525.2 | Quickwit 491.5 | **6.5% larger: a loss** |

- OpenObserve gives only an estimate of its live size: ~1,589.4 MB on `heavy` and ~398.8 MB on `real-wildchat`, under Magpie's. On `real-wildchat` the bytes its disk really allocated (470.3 MB) are also under Magpie's (523.8 MB): a loss.
- On `heavy`, ClickHouse has no result with its best settings (it ran out of memory); its older text index variant needs 1,841.1 MB there (Magpie 12% smaller).
- Stores with no text index can be smaller: DuckDB as a plain table (`duckdb/scan`: 450.4 MB on `small`, 885.8 MB on `heavy`) and ClickHouse with a plain trace table, no text index (`clickhouse/mastra` in the tables: 460.6 MB on `real-wildchat`). These three take 0.57 to 16.4 seconds to find a word (Q1).

**Load** (seconds for the whole file; lower is better). This is Magpie's clear loss. The table is release 0.1.0; [0.2.0](#release-020) is faster.

| data set | Magpie | Magpie, pieces on (option, off by default) | fastest | Magpie |
|---|---:|---:|---|---|
| `small` | 46.3 | 58.3 | DuckDB 12.9 | **3.6x slower** |
| `real-wildchat` | 40.1 | 41.4 | DuckDB 11.5 | **3.5x slower** |
| `heavy` | 158.7 | 166.8 | Tantivy 34.3 | **4.6x slower** |

- Magpie loaded with 1 indexing thread (its default), Tantivy with 8, DuckDB with one per core. Whether more threads close the gap is not measured.
- Stores with no text index load faster than Magpie too (DuckDB as a plain table, `duckdb/scan`: 6.4 s on `small`, 1.9 s on `real-wildchat`, 38.3 s on `heavy`).

**Queries** (ms, median of 7 warm runs, one query at a time; Magpie against the fastest other engine of that query).

| query | `small` | `real-wildchat` | `heavy` |
|---|---|---|---|
| Q1 count spans with a rare word | 0.012 vs 0.009 Tantivy: **loss** | 0.011 vs 0.007 Tantivy: **loss** | 0.016 vs 0.011 Tantivy: **loss** |
| Q2 the 50 newest spans with a common word | 1.3 vs 1.7 Tantivy: **win** | 0.83 vs 2.8 Tantivy: **win** | 0.88 vs 2.9 Postgres 19.0: **win** |
| Q3 count spans with an exact phrase | 0.10 vs 0.092 Tantivy: **loss** | 0.049 vs 0.033 SQLite: **loss** | 0.068 vs 0.045 SQLite: **loss** |
| Q4 read one whole trace | 0.64 vs 0.023 Tantivy: **loss** (28x) | 0.98 vs 0.013 Tantivy: **loss** (77x) | 0.71 vs 0.13 Tantivy: **loss** (5.4x) |
| Q5 the 50 newest traces of one user | 1.1 vs 0.23 SQLite: **loss** (4.8x) | 1.3 vs 0.13 SQLite: **loss** (9.7x) | 0.42 vs 0.10 SQLite: **loss** (4.1x) |
| Q6 token sums per model | 0.30 vs 4.0 DuckDB: **win** (13x) | 0.47 vs 2.4 Tantivy: **win** (5x) | 0.35 vs 1.2 Tantivy: **win** (3.3x) |
| Q7 traces where a tool failed and a given model ran | 1.2 vs 23.4 chDB: **win** (19x) | 0.10 vs 0.017 SQLite: **loss** (no trace matches) | 0.90 vs 7.8 Tantivy: **win** (8.7x) |
| Q8 count tool spans with a common word since a date | 0.97 vs 1.1 Tantivy: **win** | 0.008 vs 0.011 Tantivy: **win** | 0.28 vs 0.28 Tantivy: **win** by 2% |

- p99 (the slowest of the 7 runs) gives the same result in every cell but Q8 on `heavy`: a tie at 0.30 ms, counted as a loss.
- With pieces on (option, off by default), Q8 becomes a loss on `small` (1.3 ms) and on `heavy` (0.29 ms), and Q4 on `heavy` takes 1.4 ms; every other result stays.
- The Q1 and Q3 losses are 0.0025 to 0.023 ms. Tantivy merged to one segment after its load (not its default) is faster than Magpie on Q2 and on Q8 (`real-wildchat`, `heavy`).

Limits of this run:

- One machine and one session.
- The server engines' times include their network protocol.
- ClickHouse ran out of its 6 GiB on `heavy` (no result there).
- Doris did not stop cleanly, so it never counts.
- Postgres and ParadeDB cannot load `real-wildchat` (U+0000 in 4 spans).
- No query ran on S3; several queries at once were not tested.

### Release 0.2.0

Bulk loads of 0.2.0 are 3.3 to 7.1 times as fast as with the code before this change, side by side on one machine, with nothing to set ([F155](docs/FINDINGS.md)). Seconds on 2026-12-12, on the machine type of the table above:

| data set | Magpie | DuckDB, that day | Tantivy, that day |
|---|---:|---:|---:|
| `small` | 11.7 | 12.2 | 13.5 |
| `real-wildchat` | 8.9 | 12.0 | 21.2 |
| `heavy` | 17.9 | 173.4 | 32.6 |

- The times of DuckDB and Tantivy hold all of their work. After its load, Magpie joins its files in the background for 6 to 26 s more.
- One more change is in 0.2.0: Magpie reads only the new part of a text that starts with an earlier one. On another machine of that type, on 2026-12-13, it takes `heavy` from 17.8 to 10.1 s, `small` from 10.8 to 10.3 s and `real-wildchat` from 8.5 to 7.9 s ([F160](docs/FINDINGS.md)).

On a MacBook, we asked 0.2.0 and 0.1.0 the same 52 questions on these three data sets ([F172](docs/FINDINGS.md), 2026-12-14):

- With its files joined, 4 to 10 s after a load there, 0.2.0 is more than 5% faster on 33 questions, the same on 13, and slower by at most 0.53 ms on 6. The disk is within 1.2%.
- In the seconds before that, short questions take up to 5.1 times as long (0.03 to 0.15 ms), and a search for a part of a word up to 3.8 times (42 to 158 ms).

## Limits

- One writer process per store; no replication or automatic failover.
- Sums with a text filter visit every matching span.
- S3 mode is tested on MinIO, and once on Amazon S3 from one EC2 machine; not under a load of days.

All of them: [docs/guide/limits.md](docs/guide/limits.md).

## License

[Apache-2.0](LICENSE). The folder `crates/tantivy` is our copy of [Tantivy](https://github.com/quickwit-oss/tantivy), with a few changes, under its own license: [MIT](crates/tantivy/LICENSE).
