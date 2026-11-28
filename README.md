# Magpie

A trace store for AI agents. One engine does three jobs:

1. **Find text** in prompts and replies, in milliseconds, at any data size.
2. **Query whole traces**: "runs where a tool failed AND model X answered in a different step".
3. **Add up numbers**: tokens and cost per model, user or day.

It runs inside your app like SQLite. Its data is a folder of files that never change after they are written.

> **Status: in development. Not released.** The Rust core works and is measured. There is no package to install yet, no server, and no S3 storage. See [docs/PRODUCT.md](docs/PRODUCT.md) for the plan and what is done.

## Why

Agent traces are big text (prompts of 1 KB to several MB) in a tree of steps. The tools people use today are good at one or two of the three jobs. We measured 15 of them on the same data with checked answers: [docs/FINDINGS.md](docs/FINDINGS.md).

## Numbers so far

One laptop (Apple M5, 10 cores, 24 GB). Synthetic text. Every answer checked against a known count. Details and limits: FINDINGS F16.

| | 3.9 million spans of 25 KB (98 GB) | 100 million spans of 1 KB (93 GB) |
|---|---|---|
| Load | 590 s, 158 MB/s | 974 s, 102,650 spans/s |
| Count spans with a phrase | 0.11 ms | 0.43 ms |
| Fetch one trace | 0.02 ms | 0.04 ms |
| Newest 50 traces of a user | 0.95 ms | 1.6 ms |
| Cross-span query, newest 50 | 1.1 ms | 3.0 ms |

Known weak spots are listed in the same section. They are not hidden: sums over millions of spans, and "traces that contain a word".

## Use (Rust, from this repo)

```rust
use magpie_core::{Filter, Options, Span, Store, Text, TraceQuery};

let store = Store::open("traces", Options::default())?;

let mut span = Span::new("trace-1", "span-1", "tool_call", 1_700_000_000_000);
span.input = "look up the refund policy".into();
store.upsert(vec![span])?;          // write again when the span ends: it replaces this version
store.commit()?;                     // or wait: the store commits on a timer

let hits = store.count(&Filter { text: Some(Text::phrase("refund policy")), ..Default::default() })?;
let failed = store.find_traces(&TraceQuery {
    any_span: vec![Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() }],
    limit: 50,
    ..Default::default()
})?;
# Ok::<(), magpie_core::Error>(())
```

## Repo

| path | what |
|---|---|
| `crates/core/` | the engine |
| `bench/` | the benchmark: 8 queries with known answers, one harness per engine, and the scale test |
| `stress/` | crash, concurrency, update and long-run tests |
| `results/` | raw result files; [results/TABLES.md](results/TABLES.md) is the summary |
| `docs/` | [PRODUCT.md](docs/PRODUCT.md) plan and status · [PLAN.md](docs/PLAN.md) engine decisions · [FINDINGS.md](docs/FINDINGS.md) every measurement |
| `AGENTS.md` | rules for contributors and AI agents |

## Build and test

Needs Rust (stable) and Node 24. The other-engine harnesses also need pnpm and Docker.

```sh
cargo test --release -p magpie-core -- --test-threads=4   # unit, smoke and model tests (about 3 min)
node bench/gen.mjs dev                   # make the small test data (3 MB)
bench/magpie/run.sh dev zstd             # the 8 checked queries through the engine
bench/magpie/run.sh dev zstd live        # same, written like live agents write: every span twice, late scores
```

Bigger runs (`small` 1.1 GB, `heavy` 4.8 GB, the scale test, the other engines) are described in [bench/SPEC.md](bench/SPEC.md) and [bench/scale/README.md](bench/scale/README.md). Do not run two timed runs at the same time: the numbers will be wrong.
