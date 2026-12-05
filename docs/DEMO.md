# A 10-minute demo of Magpie

For a call with a company. What to show, in which order, with the exact commands. Every command here was run on 2026-12-03 (the steps in the viewer again on 2026-12-04 with viewer v2, by `crates/server/e2e/viewer.mjs`) (macOS; `scripts/demo.sh` with `dev` and with `small`), except `node bench/gen.mjs`: the data sets were there from before. The viewer is a read-only tool for this demo and for a first look, not a dashboard product (`docs/MARKET.md`, "Not ours").

Rules for the demo:
- Use the made-up data sets (`dev`, `small`). A real data set (`--real wildchat`) holds real chats of real people: private demos only, and never a screenshot that leaves the room.
- Do not say a speed that you did not see in the demo. The viewer shows the time of each search next to its count (from the request to the answer, measured in the browser). Measured numbers with their limits: `README.md` ("Numbers so far") and `docs/FINDINGS.md`.

## Before the call (5 minutes)

```sh
node bench/gen.mjs small                 # once: data/small/spans.ndjson, made-up text (1.1 GB). `dev` (3 MB) is enough for a quick try
scripts/demo.sh --data small             # builds the server, imports, starts it, sends 3 live runs, opens http://127.0.0.1:4318/
```

The import of `small` reads 1.1 GB: start it a few minutes before the call (it prints progress; its time is not measured). Keep the terminal open: Ctrl-C at the end stops the server and deletes the temp store. A second terminal is needed for steps 2, 6 and 7.

## 1. What it is (1 minute)

Magpie is a store for agent traces: full-text search over every prompt and answer, whole-trace queries, and sums, in one engine. Apps send OpenTelemetry (OTLP), as to any tracing backend.

Show the viewer's top right: traces, spans and bytes on disk of this store. The viewer (v2, D-ui-1) follows the light or dark setting of the system; the round switch at the top right picks one.

## 2. Send live traces (1 minute)

```sh
scripts/send-trace.sh --count 20                                   # 20 made-up agent runs over OTLP/HTTP (JSON)
scripts/send-trace.sh --fail --text "Why was I charged twice for order 77?"
```

The viewer is live ("Live · checks for new traces every 5 s" above the search box): the new runs come to the top of the list within about 5 s, with no click. A span is searchable about 0.5 s after it arrives (the commit timer). A real agent needs only `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318`; the setups for the OpenAI Agents SDK, the Vercel AI SDK, LangChain and Mastra are in `crates/server/README.md`, "From an agent framework" (from their docs; the Vercel AI SDK and LangChain ones were run with a fake model, the other two are not tested).

## 3. Full-text search (2 minutes)

In the search box of the viewer (press `/` to get there; Enter searches):
- `abandon`: a word of the made-up text that many traces have. The list is newest first, 50 at a time ("Load 50 more"), with the count of all matches and the time of the answer in the box. The strip under the box gives the numbers of all matching traces: failed, typical time, the slow 1 in 20, tokens, cost, and the bars of traces in time with their failed part.
- `refund`: the live runs of step 2 (the made-up text has no such word). The first match of each row is marked yellow.
- `"arrived damaged"` (in quotes: a phrase): the words next to each other, in the long prompts of all spans. It finds the run that `scripts/demo.sh` sent.
- `*refun*`: a piece of a word, as SQL `LIKE '%refun%'`. `refu*`: a word that starts so.
- `is:error`, `model:made-up-large`, `user:user-demo` in the box, or the same with `+ Filter` as chips; the time range chip (`Any time`, the last 15 minutes to 30 days, or from ... to).

The same through the API:

```sh
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"text": {"phrase": "arrived damaged"}}], "limit": 3, "previewChars": 80}'
curl -s localhost:4318/v1/count -d '{"filter": {"text": {"words": "refund"}}}'
```

## 4. One trace (2 minutes)

Search `refund`, then click a run with a red dot (a failed tool call):
- The span tree, each span with its bar on the trace's time axis; the failed span is red; a yellow number is the hits of the search in that span.
- Click the model call: its messages (user, answer) with every `refund` marked, and "1 of N" in the box "Find in this span" (Enter goes to the next). The tabs Raw (the span as JSON, "Copy JSON") and Attributes (every field).
- The trace's totals at the top: start, duration, spans, failed, tokens, cost, user, session. Click the session: all runs of that conversation.

## 5. Disk size (1 minute)

```sh
ls -lh data/small/spans.ndjson           # the input: JSON lines
curl -s localhost:4318/v1/storage        # {"spans": .., "traces": .., "diskBytes": ..}: the whole store, with every index
```

The viewer shows the same `diskBytes` at the top right. Measured sizes against other engines, with their limits: `docs/FINDINGS.md` (F71 against Quickwit, F72).

## 6. Delete a user (1 minute)

The data of one person goes in one call (for a GDPR request), then off the disk:

```sh
curl -s localhost:4318/v1/traces/delete -H 'content-type: application/json' -d '{"userId": "user-demo"}'   # {"tracesDeleted": .., "spansDeleted": .., ...}
curl -s -X POST localhost:4318/v1/purge -H 'content-type: application/json'                                # writes the files again without the deleted data
```

Search `user:user-demo` in the viewer: nothing. `"segmentsWithDeleted": 0` in the answer of the purge: no file of the store still holds deleted data.

## 7. A crash test (2 minutes)

A second server on its own folder. Runs are sent while the server is killed with `kill -9` (no clean stop). After a restart, every run that the server had accepted is there.

```sh
B=target/release/magpie-server; W=$(mktemp -d)
$B --dir $W/store --http-addr 127.0.0.1:4528 --grpc-addr 127.0.0.1:4527 2> $W/server.log & PID=$!
sleep 1; scripts/send-trace.sh --url http://127.0.0.1:4528 --count 300 > $W/sent.txt 2> /dev/null & SENDER=$!
sleep 4; kill -9 $PID; wait $SENDER; cat $W/sent.txt          # send-trace: 52 of 300 runs accepted
$B --dir $W/store --http-addr 127.0.0.1:4528 --grpc-addr 127.0.0.1:4527 2> $W/server2.log & PID=$!
sleep 1; curl -s 127.0.0.1:4528/v1/traces/find -d '{"limit": 0}'   # {"count":53,...}
kill $PID; rm -rf $W
```

`send-trace.sh` exits with 1 here: the runs after the kill are not accepted (each is named on stderr). On 2026-12-03 this gave 52 accepted and 53 stored: no accepted run was lost, and one more run was in the store because the kill came after its write and before its answer (the client counts it as failed; its retry would replace it, not copy it). The rule: the count is at least the accepted runs. Why: with the default `--durability disk`, the server answers 200 only after the write is in its write log on disk, and a restart replays the log. The long proof: `magpie-stress crash` and the model test (`docs/FINDINGS.md`, F17).

## After the call

Ctrl-C in the first terminal: the server stops, and the temp store is deleted.
