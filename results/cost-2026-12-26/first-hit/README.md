# The first match of a row in the viewer: one search per row, or shared searches

What: when a search matched in a deeper step, each row of the trace list sent its own `POST /v1/search`. Now 8 or more rows share their searches over HTTP/1.1 (`web/viewer/src/lib/firstHit.ts`). Old: main at 3322d25a. New: this branch.

Machine: a cloud VM, 4 cores, Linux, Node 24.24.0, headless Chromium. Load: 1.5 at the start (a build had just ended), 0.5 at the end.

```sh
node compare.mjs <old magpie-server> <new magpie-server> run.json --runs=5   # about 5 minutes; about 1 minute: --only=loops --runs=2
node compare.mjs <old magpie-server> <new magpie-server> text.json --text    # about 2 minutes
```

`NODE_PATH` names the folder of Playwright. It exits 1 when a row shows another text in old and new.

## Results (`run.json`, medians of 5, ms from the Enter key)

Requests: all `/v1` requests of one search with 50 rows (of them searches).

| Runs | Network | Requests | First 9 rows | All 50 rows |
|---|---|---|---|---|
| short (9 to 29 spans) | HTTP/1.1, loopback | 105 (50) to 58 (3) | 215 to 174 | 215 to 199 |
| | HTTP/1.1, 100 ms | 105 (50) to 58 (3) | 1,491 to 1,196 | 2,107 to 1,409 |
| | HTTP/2, 20 ms | 105 (50), no change | 266 to 263 | 295 to 311 |
| | HTTP/2, 100 ms | 105 (50), no change | 588 to 574 | 700 to 691 |
| loops of 40 turns | HTTP/1.1, loopback | 103 (50) to 66 (13) | 166 to 115 | 166 to 163 |
| | HTTP/1.1, 100 ms | 103 (50) to 66 (13) | 1,474 to 876 | 2,104 to 1,593 |
| | HTTP/2, 20 ms | 103 (50), no change | 240 to 241 | 261 to 262 |
| | HTTP/2, 100 ms | 103 (50), no change | 561 to 574 | 609 to 620 |
| loops, one of 2,000 turns | HTTP/1.1, loopback | 103 (50) to 67 (14) | 174 to 126 | 174 to 186 |
| | HTTP/1.1, 100 ms | 103 (50) to 67 (14) | 1,464 to 877 | 2,082 to 1,590 |
| | HTTP/2, 20 ms | 103 (50), no change | 238 to 237 | 250 to 255 |
| | HTTP/2, 100 ms | 103 (50), no change | 562 to 566 | 610 to 607 |

- Loopback, one long loop: the last row came 12 ms later.
- Short runs at 100 ms: the first 9 rows took 677 to 1,218 ms in the five runs, in two groups.
- `text.json`: 21 searches on 4 stores, up to 100 rows each: every row is the same in old and new.

## HTTP/2 does not share, on purpose

Sharing over HTTP/2 was built and measured (`h2-shared.json`, both viewers served from a folder). At 100 ms the loops got slower: the first 9 rows 647 to 706 ms, all rows 675 to 929 ms. Short runs did not: 742 to 714 ms.

Over HTTP/2 the browser sends all requests at once, and a loop's shared answer has up to 400 hits. So over HTTP/2 each row asks alone, as before: no time lost, and no request saved.

Later: a `contains` search (`*piece*`) shares over HTTP/2 too (`../h2-contains`).

## Files

`gen.py`: the made-up runs. `proxy.mjs`: the round trip, TCP slow start and HTTP/2 over TLS. `compare.mjs`: the run.

## Limits

- Synthetic runs, one local store, Chromium only. The networks are a model in a proxy, not a real network.
- Not measured: S3, a store larger than memory, HTTP/3, the CPU of the server.
