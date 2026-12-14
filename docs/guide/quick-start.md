# Quick start

Magpie stores the runs of AI agents, and you find them again by any word in them. There are two ways to use it:

- **The server** (`magpie-server`): your apps send OpenTelemetry traces to it, and you look at them in the browser. Start here.
- **The library** (`magpiedb`): it runs inside your app, like SQLite, with no server ([below](#the-library-in-your-app)).

Both are the same engine, and both keep the data in one folder. This page is also on the docs site: [docs.magpiedb.com/quickstart](https://docs.magpiedb.com/quickstart).

## 1. Get the server

On macOS or Linux:

```sh
curl -fsSL https://magpiedb.com/install.sh | sh
```

[The script](../../scripts/install.sh) downloads the newest release, checks its checksum, and puts `magpie-server` in `~/.local/bin`. On a Mac, that folder is often not on your `PATH`: the script then prints one `export` line. Run that line too.

Other ways (Docker, a download by hand, a build from source): [docs.magpiedb.com/install](https://docs.magpiedb.com/install).

## Try the demo

```sh
magpie-server demo
```

Open the viewer address it prints, search for `refund` and click a run. Stop the demo with Ctrl-C. It keeps its own store.

## 2. Start it

```sh
magpie-server --dir traces
```

Your data stays in the folder `traces`. The server listens on this machine only and has no API keys: read [operations.md](operations.md) before you open it to others. Ctrl-C stops it. Leave this terminal open, and use a second one for the next step.

## 3. Send a sample run

```sh
curl -fsSL https://magpiedb.com/sample.sh | bash
```

This is one made-up run of a support bot: a customer asks for a refund, a model answers, and a tool looks up the order. No model is called.

## 4. Find it

Open <http://127.0.0.1:4318> in your browser. Type `refund` in the search box, press Enter, and click the run. You see each step, how long it took, and the messages.

Everything in the browser is also a JSON API on the same port:

```sh
curl localhost:4318/v1/traces/find -d '{
  "anySpan": [{"text": {"words": "refund"}}],
  "limit": 10
}'
```

Every kind of question: [queries.md](queries.md).

## 5. Connect your own app

Magpie listens on the standard OpenTelemetry ports, so an app on the same machine finds it with no address and no key. For a Python app that calls the OpenAI SDK:

```sh
pip install openinference-instrumentation-openai opentelemetry-distro opentelemetry-exporter-otlp
opentelemetry-instrument python app.py
```

`app.py` is your own app, and its code does not change. Node.js, the Anthropic SDK and agent frameworks: [opentelemetry.md](opentelemetry.md). An app on another machine, API keys and TLS: [the same page](opentelemetry.md#point-your-app-at-magpie).

## If something does not work

```sh
magpie-server doctor
```

It checks the running server in five steps, and a step that fails says how to fix it. It sends one test span and prints the command that deletes it. In the folder of your app, `magpie-server setup` prints the setup of its agent framework and changes no file. Both: the server README, ["Check and set up from the terminal"](../../crates/server/docs/reference.md#check-and-set-up-from-the-terminal).

## The library in your app

There is no server to start. One process at a time may write to a store folder.

### Python

```sh
pip install magpiedb
```

```python
# app.py
import time
from magpiedb import Store

now = int(time.time() * 1000)  # milliseconds

with Store.open("traces") as store:
    store.upsert([
        {"traceId": "run-1", "spanId": "agent", "kind": "agent_run", "startedAt": now,
         "input": "Please refund my order"},
        {"traceId": "run-1", "spanId": "tool", "parentSpanId": "agent", "kind": "tool_call", "startedAt": now,
         "error": "timeout"},
    ])
    store.commit()  # now it can be found

    found = store.find_traces({"anySpan": [{"text": {"words": "refund"}}]})
    for run in found["traces"]:
        print(run["traceId"], run["spanCount"], "steps,", run["errorCount"], "failed")
```

`python app.py` prints `run-1 2 steps, 1 failed`. The API: [Python reference](https://docs.magpiedb.com/libraries/python).

### Node.js

```sh
npm install magpiedb
```

```js
// app.mjs
import { Store } from 'magpiedb'

const now = Date.now()
const store = await Store.open('traces')

await store.upsert([
  { traceId: 'run-1', spanId: 'agent', kind: 'agent_run', startedAt: now, input: 'Please refund my order' },
  { traceId: 'run-1', spanId: 'tool', parentSpanId: 'agent', kind: 'tool_call', startedAt: now, error: 'timeout' },
])
await store.commit() // now it can be found

const found = await store.findTraces({ anySpan: [{ text: { words: 'refund' } }] })
for (const run of found.traces) {
  console.log(run.traceId, run.spanCount, 'steps,', run.errorCount, 'failed')
}
await store.close()
```

`node app.mjs` prints the same line. The API: [Node.js reference](https://docs.magpiedb.com/libraries/node).

### Rust

In a Rust project, add the crate. To start in an empty folder, run `cargo init --bin` first.

```sh
cargo add magpiedb
```

```rust
// src/main.rs
use magpiedb::{Error, Filter, Options, Span, Store, Text, TraceQuery};

fn main() -> Result<(), Error> {
    let now = 1_764_500_000_000; // milliseconds
    let store = Store::open("traces", Options::default())?;

    let mut agent = Span::new("run-1", "agent", "agent_run", now);
    agent.input = "Please refund my order".into();
    let mut tool = Span::new("run-1", "tool", "tool_call", now);
    tool.parent_span_id = Some("agent".into());
    tool.error = Some("timeout".into());
    store.upsert(vec![agent, tool])?;
    store.commit()?; // now it can be found

    let refund = Filter { text: Some(Text::words("refund")), ..Default::default() };
    let found = store.find_traces(&TraceQuery { any_span: vec![refund], limit: 10, ..Default::default() })?;
    for run in &found.traces {
        println!("{} {} steps, {} failed", run.trace_id, run.span_count, run.error_count);
    }
    store.close()
}
```

`cargo run --release` prints the same line. The first build compiles the engine, which takes some minutes. The API: [docs.rs/magpiedb](https://docs.rs/magpiedb).

Windows and Alpine have no ready package. There, pip needs Rust to build it, and the Node package must be built from the repo: [docs.magpiedb.com/install](https://docs.magpiedb.com/install).

---

How the previous version of this page was checked: every command was run on 2026-12-12 with the published release 0.1.0 (macOS, Apple silicon), the app of step 5 against a local fake of the OpenAI API, not a real model.
