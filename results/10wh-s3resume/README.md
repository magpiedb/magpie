# F192: raw output

- `bytes.jsonl`: `python3 bytes.py <old> <new>` with `SECS=20`, then mode `thin` with `SECS=60`. One line for each run.
- `outage-at-350-mb.jsonl`: mode `outage` with `OUTAGE_AT_MB=350`.
- `plants.txt`: the unit tests with one rule of the change taken out at a time.
- `minio-old.txt`, `minio-new.txt`: the MinIO test on the old behaviour and on the change.
- `minio-suite.txt`: the whole S3 test list against MinIO on the change.
- `stub/main.go`: the stub of S3. Build it next to `bytes.py` (`cd stub && go build -o ../s3stub .`, `mkdir logs`).

`bytes.py` reads a store at `/tmp/hunt/stores/small` (made-up data: 809,982 spans, 503 MB). Change the path for another store that still has merges to do.
