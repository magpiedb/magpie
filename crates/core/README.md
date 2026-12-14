# magpiedb

**A trace store for AI agents, inside your Rust app.** Search every prompt and reply, find whole agent runs, and add up tokens and cost. Like SQLite, it needs no server: your data is one folder.

[Docs](https://docs.magpiedb.com/library-quickstart) · [Guide for Rust](https://docs.magpiedb.com/libraries/rust) · [docs.rs](https://docs.rs/magpiedb) · [GitHub](https://github.com/magpiedb/magpie) · [Changelog](https://github.com/magpiedb/magpie/blob/main/CHANGELOG.md)

## Install

```sh
cargo add magpiedb
```

In an empty folder, run `cargo init --bin` first. It needs Rust 1.89 or newer. The first build compiles the engine, which takes some minutes.

## Quick start

Save this as `src/main.rs`. It stores a tool call that failed, then finds it by its text and by its error.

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

```sh
cargo run --release
```

```text
1 span with the phrase
failed tool call in trace-1
```

## What it does

| You want to | Read |
|---|---|
| Write steps, and update them when they end | [Write spans](https://docs.magpiedb.com/libraries/write-spans) |
| Load a lot of data fast | [Load a lot of spans](https://docs.magpiedb.com/libraries/write-spans#load-a-lot-of-spans) |
| Search text, find runs, add up tokens and cost | [Query from your app](https://docs.magpiedb.com/libraries/query) |
| See why runs fail, or compare two runs | [Why](https://docs.magpiedb.com/queries/why), [Diff](https://docs.magpiedb.com/queries/diff) |
| Keep conversations and scores | [Sessions and scores](https://docs.magpiedb.com/libraries/sessions-scores) |
| Delete the data of a user, or old data | [Delete and maintain](https://docs.magpiedb.com/libraries/delete-maintenance) |

## Good to know

- **One writer.** One process writes to a store folder. Others can open it read-only.
- **Searchable after a commit.** Call `commit()`, or wait: the store commits by itself after 0.5 s (in a big load, 10 s at most).
- **Other languages.** The same engine is on [npm](https://www.npmjs.com/package/magpiedb) and [PyPI](https://pypi.org/project/magpiedb/).
- **Many apps or machines?** Send OpenTelemetry traces to [`magpie-server`](https://docs.magpiedb.com/quickstart). It uses the same engine.

All limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits). How fast it is, and how we measured: [benchmarks](https://docs.magpiedb.com/benchmarks).

## License

Apache-2.0. The search library under it, `magpiedb-tantivy`, is our copy of [Tantivy](https://github.com/quickwit-oss/tantivy) with a few changes, under its MIT license.
