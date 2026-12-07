# magpiedb

The engine of Magpie: an embedded store for AI-agent traces. One engine does three jobs:

1. Full-text search over the input and output of spans (prompts and replies).
2. Whole-trace queries: "runs where a tool failed AND the agent was asked about refunds".
3. Sums: tokens, cost and counts per model, user or day.

It runs inside your process, like SQLite. It needs Rust 1.89 or newer. A store is one folder of files that do not change after they are written. One process writes a store; other processes can open it read-only.

The same engine is in the Node package (`npm install magpiedb`), the Python package (`pip install magpiedb`) and in `magpie-server`, which takes OpenTelemetry traces over OTLP and serves a JSON query API: <https://github.com/magpiedb/magpie>.

## Example

```rust
use magpiedb::{Filter, Options, Span, Store, Text, TraceQuery};

fn main() -> Result<(), magpiedb::Error> {
    let store = Store::open("traces", Options::default())?;

    let mut span = Span::new("trace-1", "span-1", "tool_call", 1_700_000_000_000);
    span.input = "look up the refund policy".into();
    span.error = Some("timeout".into());
    store.upsert(vec![span])?;          // write again when the span ends: it replaces this version
    store.commit()?;                     // or wait: the store commits on a timer

    let hits = store.count(&Filter { text: Some(Text::phrase("refund policy")), ..Default::default() })?;
    let failed = store.find_traces(&TraceQuery {
        any_span: vec![Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() }],
        limit: 50,
        ..Default::default()
    })?;
    println!("{hits} spans with the phrase, {} traces with a failed tool call", failed.count);
    Ok(())
}
```

## Status

Version 0.1: the first release. The file format of a store has a compatibility number; a build refuses a store of another number before it changes a byte. Limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits). Measurements: [`docs/FINDINGS.md`](https://github.com/magpiedb/magpie/blob/main/docs/FINDINGS.md).

## License

Apache-2.0.
