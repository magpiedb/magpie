# What a busy writer costs in S3 requests (2026-12-26)

Counts of real requests from `GET /v1/storage` (`wire`) of `magpie-server`, against MinIO on the same machine. The cost is arithmetic: the PUT rate of the steady part of the run, over 30 days, at the us-east-1 price of S3 Standard.

- Machine: a Linux cloud container, 4 cores, shared with other work. Only counts are used, no times.
- Builds: `d8d33ff8` (first run) and `3a4a72a4` (`main`, second run).
- Load: four writers at the same time, each with a new store, 5 made-up spans per write, 420 s.

```sh
python3 b4.py <magpie-server> <minio> <an empty folder> 420 > b4-<commit>.jsonl
python3 cost.py b4-d8d33ff8.jsonl b4-3a4a72a4.jsonl > cost.txt
```

| upload interval | writes | files per upload | USD per 30 days |
|---|---|---|---|
| 10 s (default) | 1 a second | 52.4 and 52.7 | 69 and 69 |
| 30 s | 1 a second | 45.8 and 49.7 | 20 and 22 |
| 10 s | 10 a second | 53.7 and 59.3 | 71 and 78 |
| 10 s | 1 every 9 s | 14.1 and 14.5 | 19 and 20 |

The two numbers of a cell are the two runs, the smaller first. The price: 0.005 USD per 1,000 PUT, COPY, POST or LIST requests, 0.0004 USD per 1,000 GET, from the [AWS price list](https://pricing.us-east-1.amazonaws.com/offers/v1.0/aws/AmazonS3/current/us-east-1/index.json) published on 2026-12-14.

## Limits

- Seven minutes on a new store. A store of days can upload another number of files: not measured.
- MinIO, not Amazon S3. Made-up spans of about 200 words each.
- The first minute is left out. Files per upload over the whole run (39 to 50 at 1 write a second) are lower, because the first uploads are small.
- Not in the cost: storage, transfer, the cleanup's LIST and GET (its first delete comes after 30 minutes).

Files: `b4.py`, `rig.py` (the load), `cost.py` (the arithmetic), `b4-*.jsonl` (raw), `cost.txt`.
