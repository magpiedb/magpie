# Quick start

Magpie stores the traces of AI agents. You can use it in two ways:

- **The server** (`magpie-server`). Your apps send OpenTelemetry traces to it. You ask questions over a JSON API.
- **The library** (`magpiedb`). It runs inside your app, like SQLite. There is no server. Rust, Node and Python.

Both use the same engine and the same store: one folder of files.

Release 0.1.0 is out (2026-12-06): the server is a download and a Docker image, and the library is on crates.io, npm and PyPI (`magpiedb`). You can also build both from this repo: you need Rust (stable).

Every command and every answer on this page was run on 2026-12-04 (macOS, Apple silicon, the code of `main`; the part "Check the server, and set up your app" on 2026-12-06). The download commands, the image and the package installs were run on 2026-12-06 against the published release 0.1.0.

## 0. The fastest way: the demo

On macOS or Linux, one command installs the newest release (it checks the checksum; the program goes to `~/.local/bin`), and the demo writes sample agent runs (made-up text) into a store of their own and starts the server:

<!-- check: skip -->
```sh
curl -fsSL https://raw.githubusercontent.com/magpiedb/magpie/main/scripts/install.sh | sh
magpie-server demo
```

Open the address it prints first (`http://127.0.0.1:4318/`). With no `--dir`, `magpie-server` keeps its store in the data folder of the user: `~/Library/Application Support/magpie/traces` on macOS, `~/.local/share/magpie/traces` on Linux (the demo: `.../magpie/demo`). The demo and the default folder need a release after 0.1.0; with 0.1.0, follow the steps below. The script: [`scripts/install.sh`](../../scripts/install.sh).

## 1. Get the server

### Download

Every release has `magpie-server` ready to run for macOS and Linux, and a Docker image.

| your system | `P` |
|---|---|
| macOS, Apple silicon (M1 and newer) | `macos-arm64` |
| macOS, Intel | `macos-x64` |
| Linux, x64 (glibc 2.17 or newer: most systems since 2014; not Alpine) | `linux-x64` |
| Linux, arm64 (glibc 2.17 or newer) | `linux-arm64` |

<!-- check: skip -->
```sh
mkdir -p ~/magpie-try && cd ~/magpie-try    # any empty folder
V=0.1.0 P=macos-arm64                       # the release, and your system from the table
curl -fLO "https://github.com/magpiedb/magpie/releases/download/v$V/magpie-server-$V-$P.tar.gz"
curl -fLO "https://github.com/magpiedb/magpie/releases/download/v$V/SHA256SUMS"
grep " magpie-server-$V-$P.tar.gz\$" SHA256SUMS | shasum -a 256 -c    # Linux without shasum: sha256sum -c
tar -xzf "magpie-server-$V-$P.tar.gz"
export PATH="$PWD/magpie-server-$V-$P:$PATH"
```

The check must print `magpie-server-0.1.0-macos-arm64.tar.gz: OK`. The folder holds `magpie-server`, `LICENSE` and a short `README.md`. Then go to step 2.

- macOS: the program is not signed with an Apple Developer ID. A download with `curl` starts as it is. A download with a browser gets a mark, and macOS refuses to start the program: remove the mark with `xattr -dr com.apple.quarantine magpie-server-$V-$P`.
- Every release, with its notes: <https://github.com/magpiedb/magpie/releases>.

**With Docker** (amd64 and arm64). This command takes the place of step 2:

<!-- check: skip -->
```sh
docker run --rm -p 127.0.0.1:4318:4318 -p 127.0.0.1:4317:4317 -v magpie-data:/data ghcr.io/magpiedb/magpie-server:0.1.0
```

The store is in the volume `magpie-data`; the container runs as a user without rights, and has a health check. The tag `latest` is the newest release. Keys, TLS, Compose and Kubernetes: [`crates/server/README.md`, "Docker"](../../crates/server/README.md#docker).

### Or build it

You need `git` and stable Rust. Get the code of release 0.1.0, then build the server and put it on your `PATH`:

```sh
git clone --depth 1 --branch v0.1.0 https://github.com/magpiedb/magpie ~/src/magpie
export REPO=~/src/magpie                    # the folder of the repo
(cd "$REPO" && cargo build --release -p magpie-server)
export PATH="$REPO/target/release:$PATH"
mkdir -p ~/magpie-try && cd ~/magpie-try    # any empty folder
```

The first build takes some minutes.

## 2. Start the server

```sh
magpie-server --dir ./traces
```

It prints one line and waits. Keep it open, and use a second terminal for the next steps.

```text
magpie-server: store ./traces, 0 spans; no API keys; no price table; no mask policy. OTLP/HTTP and query API on http://127.0.0.1:4318, OTLP/gRPC on 127.0.0.1:4317. GenAI mapping v3 (semantic-conventions-genai v0.1.0). Viewer: http://127.0.0.1:4318/
```

- `./traces` is the store: one folder that holds all the data. The server makes it.
- Port 4318 takes OTLP over HTTP and the query API. Port 4317 takes OTLP over gRPC.
- By default the server listens on `127.0.0.1` only, and has no API keys. Before you open it to other machines, read [operations.md](operations.md).
- The server also serves a read-only viewer at `http://127.0.0.1:4318/` ([the viewer](#the-viewer), below).
- Ctrl-C stops the server. It closes the store. The data stays in `./traces`.

## 3. Send a trace

An app with an OpenTelemetry SDK needs no code change. Set two environment variables (more in [opentelemetry.md](opentelemetry.md)):

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

To try it without an app, send OTLP as JSON with `curl`. This trace has two steps: a model call, and a tool call that failed.

```sh
cat > trace.json <<'EOF'
{"resourceSpans": [{
  "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "support-bot"}}]},
  "scopeSpans": [{"spans": [
    {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174",
     "name": "chat gpt-4o", "startTimeUnixNano": "1764500000000000000", "endTimeUnixNano": "1764500002000000000",
     "attributes": [
       {"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}},
       {"key": "gen_ai.request.model", "value": {"stringValue": "gpt-4o"}},
       {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "120"}},
       {"key": "gen_ai.usage.output_tokens", "value": {"intValue": "40"}},
       {"key": "user.id", "value": {"stringValue": "user-7"}},
       {"key": "gen_ai.prompt", "value": {"stringValue": "What is your refund policy?"}},
       {"key": "gen_ai.completion", "value": {"stringValue": "You can get a refund within 30 days."}}]},
    {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b175", "parentSpanId": "eee19b7ec3c1b174",
     "name": "execute_tool lookup_order", "startTimeUnixNano": "1764500000500000000", "endTimeUnixNano": "1764500001000000000",
     "status": {"code": 2, "message": "order service timeout"},
     "attributes": [
       {"key": "gen_ai.operation.name", "value": {"stringValue": "execute_tool"}},
       {"key": "gen_ai.tool.call.arguments", "value": {"stringValue": "{\"order\": 4411}"}}]}
  ]}]}]}
EOF
curl -s localhost:4318/v1/traces -H 'content-type: application/json' -d @trace.json
sleep 2   # wait for the next commit
```

```json
{}
```

`{}` means that every span is stored. A span can be found after the next commit (the `sleep 2`). The server commits every 0.5 s, and a commit takes some time too (in all, 1.1 to 1.2 s on the test machine while other builds ran).

## 4. Ask questions

**Find text.** How many steps have the phrase "refund policy"?

```sh
curl -s localhost:4318/v1/count -d '{"filter": {"text": {"phrase": "refund policy"}}}'
```

```json
{"count":1}
```

**Ask about whole traces.** Which traces have a tool call that failed?

```sh
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"kind": "tool_call", "hasError": true}], "limit": 10}'
```

```json
{"count":1,"traces":[{"traceId":"5b8efff798038103d269b633813fc60c","rootSpanId":"eee19b7ec3c1b174","startedAt":1764500000000,"endedAt":1764500002000,"name":"chat gpt-4o","userId":"user-7","sessionId":null,"spanCount":2,"errorCount":1,"inputTokens":120,"outputTokens":40,"costNanos":0}],"nextCursor":null}
```

**Add up numbers.** Tokens per model:

```sh
curl -s localhost:4318/v1/aggregate -d '{"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens"]}'
```

```json
{"rows":[{"count":1,"key":null,"sums":[0,0]},{"count":1,"key":"gpt-4o","sums":[120,40]}]}
```

The row with `"key": null` is the tool call: it has no model.

**Search the errors.** How many steps failed with the word "timeout" in the error?

```sh
curl -s localhost:4318/v1/count -d '{"filter": {"errorText": {"words": "timeout"}}}'
```

```json
{"count":1}
```

**Read the trace.** Every step, with its text:

```sh
curl -s localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c | head -c 300; echo
```

```text
{"spans":[{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b174",...
```

Every query type, with examples: [queries.md](queries.md).

<!-- check: stop -->

## The viewer

Open `http://127.0.0.1:4318/` in a browser (the server of step 2). With the trace of step 3:

- The list shows 1 trace, `chat gpt-4o`, with a red dot: one of its steps failed. Above the table, the numbers of the traces in the list: failed, typical time, the slow 1 in 20, tokens, cost, and bars of the traces in time.
- Type `"refund policy"` in the search box and press Enter: "1 match your search", and the phrase is marked yellow. The box also takes `refu*` (a word that starts so), `*fund*` (a piece of a word), `model:gpt-4o`, `user:user-7` and `is:error`. `+ Filter` adds the same as chips; the chip on the left picks a time range.
- Click the trace: its steps as a tree on a time axis (the failed tool call is red), and the selected step: its input and answer (tab Messages), the step as JSON (Raw), every field and attribute (Attributes). The box "Find in this span" marks every hit; Enter goes to the next one.
- "Sessions" at the top lists the conversations. The top right shows the size of the store; the round switch there picks light or dark (default: as your system).

The viewer only reads: it calls the query API, never a route that writes. With `--auth keys` it asks for a key with the `read` right and keeps it in that browser tab only. `--no-ui` turns it off. More: the server README, ["Viewer"](../../crates/server/README.md#viewer).

## Check the server, and set up your app

`magpie-server doctor` checks a running server in five steps. It sends one test span, so it adds one trace to the answers of step 4: run it after them.

```sh
magpie-server doctor
```

```text
magpie-server doctor 0.1.0: http://127.0.0.1:4318
PASS  server   it answers, and its store does not refuse writes (GET /healthz: ok)
PASS  auth     the server takes requests with no API key
PASS  version  0.1.0, the same as this doctor (store format 14, GenAI mapping v3)
PASS  send     1 test span taken over OTLP/HTTP (protobuf): trace b564193805658d50496957d2c43bc3f0
PASS  query    the test span is found by its word, 0.6 s after it was sent
All 5 checks passed.
The test span stays in the store (trace b564193805658d50496957d2c43bc3f0, service magpie-doctor). To delete it:
  curl -sS --noproxy '*' 'http://127.0.0.1:4318/v1/traces/delete' -H 'content-type: application/json' -d '{"traceIds":["b564193805658d50496957d2c43bc3f0"]}'
```

The trace id and the time are new in each run. A step that fails says how to fix it. The exit code is 0 only when all five pass, and `--json` gives the same report to a program or a coding agent.

In the folder of your app, `magpie-server setup` prints how the app sends its traces: it finds the agent framework (OpenAI Agents SDK, LangChain and LangGraph, LlamaIndex, Vercel AI SDK, Mastra) in `package.json`, `pyproject.toml` or `requirements.txt`, and prints the install line, the variables and the code from [opentelemetry.md](opentelemetry.md#from-an-agent-framework). It changes no file. In 0.1.0 it prints an older code for the Vercel AI SDK, with no `sdk` to shut down: use the code of the server README. Both commands: the server README, ["Check and set up from the terminal"](../../crates/server/README.md#check-and-set-up-from-the-terminal).

## 5. Or: the library in your app

No server here. The store is a folder that your app opens. One process at a time may write to a folder.

### Node

```sh
mkdir -p my-node-app && cd my-node-app
npm init -y > /dev/null && npm install magpiedb > /dev/null
cat > app.mjs <<'EOF'
import { Store } from 'magpiedb'

const store = await Store.open('./traces')
await store.upsert([
  { traceId: 't1', spanId: 's1', kind: 'agent_run', startedAt: Date.now(), input: 'please refund my order' },
  { traceId: 't1', spanId: 's2', parentSpanId: 's1', kind: 'tool_call', startedAt: Date.now(), error: 'timeout' },
])
await store.commit()
const found = await store.findTraces({ anySpan: [{ text: { words: 'refund' } }], limit: 10 })
console.log(found.count, found.traces[0].traceId, found.traces[0].spanCount)
await store.close()
EOF
node app.mjs
cd ..
```

```text
1 t1 2
```

The API of the package: [`bindings/node/README.md`](../../bindings/node/README.md).

### Python

In a virtual environment (Homebrew's Python and many Linux systems refuse `pip install` outside one):

```sh
mkdir -p my-python-app && cd my-python-app
python3 -m venv .venv && .venv/bin/pip install -q magpiedb
cat > app.py <<'EOF'
import time
from magpiedb import Store

now = int(time.time() * 1000)  # times are Unix milliseconds
with Store.open("./traces") as store:
    store.upsert([
        {"traceId": "t1", "spanId": "s1", "kind": "agent_run", "startedAt": now, "input": "please refund my order"},
        {"traceId": "t1", "spanId": "s2", "parentSpanId": "s1", "kind": "tool_call", "startedAt": now, "error": "timeout"},
    ])
    store.commit()
    found = store.find_traces({"anySpan": [{"text": {"words": "refund"}}], "limit": 10})
    print(found["count"], found["traces"][0]["traceId"], found["traces"][0]["spanCount"])
EOF
.venv/bin/python app.py
cd ..
```

```text
1 t1 2
```

Method names are in snake_case (`find_traces`); the keys of the dicts are in camelCase (`anySpan`). The API: [`bindings/python/README.md`](../../bindings/python/README.md).

### Rust

```sh
cargo new --quiet my-rust-app && cd my-rust-app
cargo add --quiet magpiedb
cat > src/main.rs <<'EOF'
use magpiedb::{Filter, Options, Span, Store, Text, TraceQuery};

fn main() -> Result<(), magpiedb::Error> {
    let store = Store::open("traces", Options::default())?;

    let mut span = Span::new("trace-1", "span-1", "tool_call", 1_700_000_000_000);
    span.input = "look up the refund policy".into();
    span.error = Some("timeout".into());
    store.upsert(vec![span])?; // write it again when the span ends: it replaces this version
    store.commit()?;           // or wait: the store commits on a timer (0.5 s)

    let hits = store.count(&Filter { text: Some(Text::phrase("refund policy")), ..Default::default() })?;
    let failed = store.find_traces(&TraceQuery {
        any_span: vec![Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() }],
        limit: 50,
        ..Default::default()
    })?;
    println!("{hits} span with the phrase; failed tool calls in {} trace: {}", failed.count, failed.traces[0].trace_id);
    store.close()
}
EOF
cargo run --quiet --release
cd ..
```

```text
1 span with the phrase; failed tool calls in 1 trace: trace-1
```

The first build of the app compiles the engine (some minutes). The docs of the Rust API: <https://docs.rs/magpiedb>.

### From this repo instead

To use the code of this repo instead of the published packages (you need stable Rust; for Node also Node 24, for Python also [`uv`](https://docs.astral.sh/uv/)):

```sh
# Node: build the package, then install it into your app instead of `npm install magpiedb`
(cd "$REPO/bindings/node" && npm ci && npm run build) > /dev/null
npm install "$REPO/bindings/node" > /dev/null

# Python: build the package into a virtual environment, then run your app with its Python
(cd "$REPO/bindings/python" && uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv) > /dev/null 2>&1
"$REPO/bindings/python/.venv/bin/python" app.py

# Rust: take the crate from the repo instead of `cargo add magpiedb`
cargo add --quiet magpiedb --path "$REPO/crates/core"
```

## Next

| You want to | Read |
|---|---|
| Send traces from your app or framework | [opentelemetry.md](opentelemetry.md) |
| Ask every kind of question | [queries.md](queries.md) |
| Run it for a company: keys, TLS, tenants, retention, deletes, backup, S3 | [operations.md](operations.md) |
| Know what it cannot do yet | [limits.md](limits.md) |
| Show it to someone in 10 minutes | [`docs/DEMO.md`](../DEMO.md) |
