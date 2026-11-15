# Magpie

An embedded store for AI-agent traces. A library, not a server. Full-text search over prompts, whole-trace queries and sums in one engine, with data files that can live on object storage.

**State: research done, product not started.** This repo holds the measurements and the plan.

- [FINDINGS.md](FINDINGS.md): what we measured, on 10 engines and 2 data sizes, with the limits of each result.
- [PLAN.md](PLAN.md): what we build on those findings, in what order, and what we do not build.
- [bench/SPEC.md](bench/SPEC.md): the benchmark contract. 8 queries, each checked against a known correct answer.
- [results/](results/): raw result files. [results/TABLES.md](results/TABLES.md) is the summary.

## Run the benchmark

Needs Node 24, pnpm, Rust, Docker.

```sh
pnpm install
node bench/gen.mjs small      # 1.1 GB
node bench/gen.mjs heavy      # 4.8 GB
bench/run-all.sh small        # DuckDB, Tantivy, Quickwit, ClickHouse, one at a time
bench/run-round2.sh           # SQLite, LanceDB, Postgres
node bench/report.mjs
```

Design tests on Tantivy: `bench/tantivy-deep/run.sh <fresh|io|io-sstable|groupby|bigspan> <small|heavy>`.

The Mastra baseline needs a built checkout of the mastra repo: `MASTRA_REPO=/path/to/mastra bench/mastra-duckdb/run.sh small`.

Do not run two timed runs at the same time. Our first numbers were wrong by 2x to 5x because of that.
