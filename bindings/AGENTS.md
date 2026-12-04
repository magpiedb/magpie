# bindings: the Node and Python packages, the Mastra adapter

Read the root `AGENTS.md` first. Commands: `docs/agents/commands.md` in the repo root, section "Packages".

```
bindings/node/      magpiedb (npm): napi-rs binding of the engine. README.md, index.d.ts, test/
bindings/python/    magpiedb (PyPI, `import magpiedb`): pyo3 + maturin binding of the engine, one abi3 wheel for CPython 3.9+. README.md, python/magpiedb/__init__.pyi, tests/
bindings/mastra/    magpiedb-mastra (private, never published): Mastra observability store (spans, traces) on the Node package. README.md: mapping, Mastra test counts, gaps
testdata/           query-examples.json: queries with answers that the Node package and the server both run (the JSON contract, D24)
testdata/stores/    the release fixtures (D255): stores of the current format (13, D282) and their expected answers; never edited by hand (crates/core/AGENTS.md)
```

## Shared query examples

- In `testdata/query-examples.json`, cases after the `write` case see 5 more spans. Put new cases that do not need them above it.
- See `crates/core/AGENTS.md`: a JSON change hits all three.
- The spans and scores of a `write`, `upsert` or `writeScores` are read by ONE function of the engine in both packages: `magpiedb::internals::items` (straight into the values; see "JSON from outside" in `crates/core/AGENTS.md`). The Node package read them into `serde_json::Value` first, and in a build with the feature `raw_value` on (a build of the whole workspace) the attributes of a span changed on the way. Never put a reader of JSON of your own into a package.
- See `crates/core/docs/agent-queries.md`: packages must call `aggregate_query`.

## Threads and deep JSON

- A Node call runs on a blocking thread of the tokio runtime of napi-rs (2 MiB of stack); a Python call runs on the thread of the Python caller (`Python::detach` keeps the thread). Every JSON text of a call is read with `magpiedb::internals::read_json` (`parse`, and `items` in the core): a deep text needs no stack of that thread (D130). Before, a debug addon of Node stopped the process on `findTraces` with 127 levels of `not` (F65). `test/deep.test.mjs` and `tests/test_deep.py` run every call with 127 to 200,000 levels: run them on a debug build too (`npm run build:debug`; `maturin develop` without `--release`), then build release again.
