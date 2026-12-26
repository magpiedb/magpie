# The windows of `POST /v1/traces/stats`: fewer query plans for a query with a join

Date: 2026-12-26. Machine: Linux x64, 4 CPUs, 15 GB, no other work running; the load is in each file. All data is made up.
Old: commit 6304501b. New: the commit that adds this folder.

| File | What |
|---|---|
| `gen.py` | makes the two stores: `uniq` (300,000 traces of 4 spans in 30 days, 7.2 million unique words), `idle` (800,030 traces of 2 spans: 5 thin hours after 65 dense ones) |
| `bench.py` | old, new, new, old on one finished store: warm median, first call, memory; fails when an answer differs |
| `idle.txt`, `uniq.txt` | its output |
| `s3.py`, `rig.py`, `s3.txt` | what a reader with an empty cache fetches from a bucket (MinIO, 30 ms added per request) |

```sh
python3 bench.py --make <new server> idle <folder>/idle      # 1 minute; the same with uniq
python3 bench.py <folder>/idle <old server> <new server>     # 1 to 2 minutes
python3 bench.py <folder>/uniq <old server> <new server> '*efun*'   # 3 minutes
python3 s3.py <folder>/uniq <old server> <new server>        # needs minio in PATH
```

The first run after an import can say "the store changed": the server still merges. Run it again.

## Limits

- One machine, made-up data, one request at a time. No real bucket.
- 2 to 20 warm calls a run: differences of 2 ms are noise.
- A query with steps and a query with no join keep the windows of before: nothing gained.
- Memory is the peak of the process over its idle state, with the pages of the files it reads.
