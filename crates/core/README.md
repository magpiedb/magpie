# magpiedb

The engine of Magpie: an embedded store for AI-agent traces. One engine does three jobs:

1. Full-text search over the input and output of spans (prompts and replies).
2. Whole-trace queries: "runs where a tool failed AND the agent was asked about refunds".
3. Sums: tokens, cost and counts per model, user or day.

It runs inside your process, like SQLite. It needs Rust 1.89 or newer. A store keeps its index files and write log in one folder. One process writes a store; other processes can open it read-only.

The same engine is in the Node package (`npm install magpiedb`), the Python package (`pip install magpiedb`) and in `magpie-server`, which takes OpenTelemetry traces over OTLP and serves a JSON query API: <https://github.com/magpiedb/magpie>.

## Example

In an empty folder, run `cargo init --bin`, then `cargo add magpiedb`. Save this as `src/main.rs`:

```rust
use magpiedb::{Filter, Options, Span, Store, Text, TraceQuery};

fn main() -> Result<(), magpiedb::Error> {
    let store = Store::open("traces", Options::default())?;

    let mut span = Span::new("trace-1", "span-1", "tool_call", 1_700_000_000_000);
    span.input = "look up the refund policy".into();
    span.error = Some("timeout".into());
    store.upsert(vec![span])?; // write it again when the span ends: it replaces this version
    store.commit()?;           // or wait: the store commits on a timer

    let phrase = Filter { text: Some(Text::phrase("refund policy")), ..Default::default() };
    println!("{} span with the phrase", store.count(&phrase)?);

    let failed_tool = Filter {
        kind: Some("tool_call".into()),
        has_error: Some(true),
        ..Default::default()
    };
    let found = store.find_traces(&TraceQuery {
        any_span: vec![failed_tool],
        limit: 50,
        ..Default::default()
    })?;
    for trace in &found.traces {
        println!("failed tool call in {}", trace.trace_id);
    }
    store.close()
}
```

```text
1 span with the phrase
failed tool call in trace-1
```

Use `cargo run --release`: the default debug build is not optimized. The first build compiles the engine, which takes some minutes.

## Load a lot

Not in 0.1.0, it comes with the next release.

```rust
use magpiedb::{Durability, Options, Span, Store};

fn load(batches: impl Iterator<Item = Vec<Span>>) -> Result<(), magpiedb::Error> {
    // With a write log (Durability::Disk, the default) the load is as safe as every write.
    let store = Store::open("traces", Options { durability: Durability::None, ..Default::default() })?;
    for batch in batches {
        store.write(batch)?;             // some thousand spans at a time
    }
    store.commit()?;                     // once, at the end: each commit in between costs time
    store.close()
}
```

A store that takes 32 MB of spans with no commit in between builds its files on several threads side by side, until the first pause of the writes. There is nothing to set. Good to know:

- **Memory.** A load uses a quarter of the memory of the machine (or of its container), at most 2 GiB. `Options::load_memory_bytes` sets another limit; `Some(0)` turns the threads off. With fewer than 4 CPUs, less than about 1.2 GB, or `pieces`, the store loads on one thread, as before.
- **Commits.** The store commits by itself after 10 seconds, or after 700 MB of text at the latest (with a limit of 2 GiB; 1 GB at most). So while the load runs, a query finds a span after 10 seconds at the latest, not after `commit_interval`. With no timer (`commit_interval: None`) only the text limit and your own `commit` count.
- **A crash.** With a write log, every write that returned is there after the next open, which applies up to 10 seconds of the load again (5 to 10 s on a machine with 16 CPUs, F155). With `Durability::None`, the writes after the last commit are gone: load them again.
- **After the load** the store joins its files in the background. That starts 1 second after the load: a `close` before it waits for nothing, a later one waits for the joins that run. What is left goes on when a program opens the store to write, `magpie-server` too. A store that is loaded, closed and then only read keeps its many files, and short questions take longer there (F155).

## Status

Version 0.1: the first release. The file format of a store has a compatibility number; a build refuses a store of another number before it changes a byte. Limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits). Measurements: [`docs/FINDINGS.md`](https://github.com/magpiedb/magpie/blob/main/docs/FINDINGS.md).

## License

Apache-2.0. The search library under it, `magpiedb-tantivy`, is our copy of [Tantivy](https://github.com/quickwit-oss/tantivy) with a few changes, under its MIT license.
