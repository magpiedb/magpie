# The refresh of a read-only server lists only newer manifests

What: the bytes of the answers that a read-only `magpie-server --s3` gets for its refreshes, before (3a4a72a4) and after the change. Both readers ran side by side on one bucket, each behind a proxy that counts.

| 95 s, times / 20 | before | after |
|---|---:|---:|
| idle: LIST requests | 369 | 365 |
| idle: bytes of the LIST answers | 4,743,576 | 126,243 (-97%) |
| idle: largest LIST answer | 20,112 | 537 |
| idle: bytes of all answers | 9,538,065 | 4,920,732 (-48%) |
| busy: LIST requests | 324 | 329 |
| busy: bytes of the LIST answers | 9,775,029 | 141,561 (-99%) |
| busy: largest LIST answer | 43,675 | 537 |
| busy: bytes of all answers | 25,263,159 | 15,629,691 (-38%) |

- An answer that names no manifest has 306 bytes, however many manifests the bucket holds.
- The number of LIST requests is one per refresh, as before. S3 bills a LIST by the request, so this saves no money there.
- Both readers reached the last write of the writer at the end of each mode (the script stops with an error if one does not).

Command (about 4 minutes with 95; the default of 20 s per mode takes about 1 minute):

```sh
MINIO_BIN=<minio> python3 compare.py <old magpie-server> <new magpie-server> 95 > counts.json
```

Files: `compare.py`, `counts.json`.

Limits: one Linux machine with 4 cores, busy with other builds; a local MinIO, not Amazon S3; one run; bodies only, no headers. Every time of the servers is 1/20 of its default, so the number of manifests in the bucket is the one of the defaults. Time was not measured.
