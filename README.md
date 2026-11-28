# Magpie

A store for AI-agent traces. It runs inside your app like SQLite, or as one small server. Full-text search over prompts, whole-trace queries and sums in one engine, with data files that can live on object storage.

**State: M1 and M1.5 done (trace-native core on one disk, FINDINGS F15 and F16). Scale test: 98 GB and 100 million spans on one laptop, every answer checked. Next: M2 (write log).** This repo holds the measurements and the plan.

- [PRODUCT.md](PRODUCT.md): the product plan. Who uses it, its parts, repos, milestones, open decisions. Start here.
- [FINDINGS.md](FINDINGS.md): what we measured, on 15 engines and 2 data sizes, with the limits of each result.
- [PLAN.md](PLAN.md): what we build on those findings, in what order, and what we do not build.
- [bench/SPEC.md](bench/SPEC.md): the benchmark contract. 8 queries, each checked against a known correct answer.
- [results/](results/): raw result files. [results/TABLES.md](results/TABLES.md) is the summary.

## Build and test the core

```sh
cargo test --release -p magpie-core     # unit, model (204 random cases) and smoke tests
bench/magpie/run.sh small zstd          # the 8 checks through magpie-core
cargo run --release -p magpie-stress -- crash   # also: concurrent, updates, bigspan, soak, ingest-max
bench/magpie/run.sh small zstd live     # live traffic: every span written twice, late scores
cargo run --release -p magpie-scale -- run --spans 3925153 --span-bytes 25000   # 98 GB, needs 175 GB free (bench/scale/README.md)
```

On a Mac whose default SDK is newer than its linker, set `SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk`.

## Run the benchmark

Needs Node 24, pnpm, Rust, Docker.

```sh
pnpm install
node bench/gen.mjs small      # 1.1 GB
node bench/gen.mjs heavy      # 4.8 GB
bench/run-all.sh small        # DuckDB, Tantivy, Quickwit, ClickHouse, one at a time
bench/run-round2.sh           # SQLite, LanceDB, Postgres
bench/run-round3.sh           # ParadeDB, GreptimeDB, Elasticsearch, Doris, OpenObserve
node bench/report.mjs
```

Design tests on Tantivy: `bench/tantivy-deep/run.sh <fresh|io|io-sstable|groupby|bigspan> <small|heavy>`.

The Mastra baseline needs a built checkout of the mastra repo: `MASTRA_REPO=/path/to/mastra bench/mastra-duckdb/run.sh small`.

Do not run two timed runs at the same time. Our first numbers were wrong by 2x to 5x because of that.
