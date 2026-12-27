# magpiedb

**A trace store for AI agents, inside your Python app.** Search every prompt and reply, find whole agent runs, and add up tokens and cost. Like SQLite, it needs no server: your data is one folder.

[Docs](https://docs.magpiedb.com/library-quickstart) · [API reference](https://docs.magpiedb.com/libraries/python) · [GitHub](https://github.com/magpiedb/magpie) · [Changelog](https://github.com/magpiedb/magpie/blob/main/CHANGELOG.md)

## Install

```sh
pip install magpiedb
```

CPython 3.9 or newer, with wheels for macOS and Linux (x64, arm64). On Windows and Alpine, [build it from source](https://docs.magpiedb.com/install#build-from-source).

## Quick start

Save this as `app.py`. It stores one agent run with a tool that failed, then finds the run by a word of the prompt.

```python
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

```sh
python app.py
```

```text
run-1 2 steps, 1 failed
```

## More questions you can ask

Put these inside the `with` block:

```python
    # Which steps say "refund policy"?
    store.search({"filter": {"text": {"phrase": "refund policy"}}})

    # In which runs did a tool fail?
    store.find_traces({"anySpan": [{"kind": "tool_call", "hasError": True}]})

    # How many tokens did each model use?
    store.aggregate({"groupBy": {"field": "model"}, "metrics": ["totalTokens", "costNanos"]})
```

## What it does

| You want to | Read |
|---|---|
| Write steps, and update them when they end | [Write spans](https://docs.magpiedb.com/libraries/write-spans) |
| Search text, find runs, add up tokens and cost | [Query from your app](https://docs.magpiedb.com/libraries/query) |
| See why runs fail, or compare two runs | [Why](https://docs.magpiedb.com/queries/why), [Diff](https://docs.magpiedb.com/queries/diff) |
| Keep conversations and scores | [Sessions and scores](https://docs.magpiedb.com/libraries/sessions-scores) |
| Hide private data before it is stored | [Masking](https://docs.magpiedb.com/libraries/write-spans#mask-private-data) |
| Delete the data of a user, or old data | [Delete and maintain](https://docs.magpiedb.com/libraries/delete-maintenance) |

## Good to know

- **One writer.** One process writes to a store folder. Others can open it with `read_only=True`.
- **Searchable after a commit.** Call `commit()`, or wait: the store commits by itself after 0.5 s (in a big load, 10 s at most).
- **Names.** Methods are in snake_case (`find_traces`). Keys inside the dicts are in camelCase (`anySpan`), as in the other languages.
- **Threads.** A call releases the GIL, so other threads run. There is no asyncio API.
- **Long text that repeats can be stored once.** An agent sends the same history with each call. When long texts of one trace share enough, the store keeps the shared part one time. You read every text back whole. `pieces=False` turns this off.
- **Many apps or machines?** Send OpenTelemetry traces to [`magpie-server`](https://docs.magpiedb.com/quickstart). It uses the same engine.

All limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits).

## License

Apache-2.0
