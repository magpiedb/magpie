# The model column of the viewer: one request per row, or shared requests

What: the trace list and a session page asked `POST /v1/aggregate` once per row. Now 8 or more new rows share their requests (`web/viewer/src/lib/models.ts`). Old: main at 3a4a72a4. New: this branch.

Machine: a cloud VM, 4 cores (Intel Xeon 2.10 GHz), Linux, Node 24.24.0, headless Chromium. **The machine was busy** (other builds; load 3 to 5): the counts, bytes and models are proof, the times are not final.

Run (about 2 minutes; needs python3 and Playwright with Chromium; `NODE_PATH` names the folder of Playwright):

```sh
node compare.mjs <old magpie-server> <new magpie-server> run.json --runs=3
```

It exits 1 when a row has other models in old and new.

## Results (`run.json`, 3 opens of each page, medians)

| Page | Rows | Requests | Bytes sent | ms, loopback | ms, 50 ms round trip |
|---|---|---|---|---|---|
| `/` | 50 | 50 to 7 | 33,100 to 12,407 | 87 to 95 | 506 to 216 |
| session `big`, 6 models | 500 | 500 to 7 | 331,000 to 81,714 | 856 to 211 | 4,632 to 290 |
| session `mid`, 25 models | 200 | 200 to 26 | 132,200 to 126,612 | 356 to 407 | 1,856 to 613 |
| session `many`, 200 models | 200 | 200 to 201 | 132,400 to 137,462 | 447 to 406 | 1,893 to 2,015 |
| live, 20 new traces in 20 s | | 20 to 20 | | | |

ms: from the first of these requests to the last answer. Every row showed the same models in the same order.

## Files

- `gen.py`: the made-up spans (24,400 traces). `compare.mjs`: the run.
- `chunk-size.txt`: why a request has up to 500 ids: with 100, the 500 rows were not faster on loopback.
- `half-limit.json`: an earlier version (100 ids, models up to half the rows; its `mid` had 50 models, 7 opens). `mid` was slower on loopback (456 to 736 ms) and sent twice the bytes: why the limit is a quarter of the rows.

## Limits

- Synthetic spans, short trace ids (7 characters). With ids of 32 characters each request of a batch is larger.
- One local store, HTTP/1.1, one browser. Not measured: S3, a store larger than memory, HTTP/2.
- With too many models a page costs one more request and one more round trip than before.
