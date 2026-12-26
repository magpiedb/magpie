# One line for a trouble with the bucket, not one per try

What: the lines that `magpie-server --s3` prints while the bucket cannot be used. Old: main at 3a4a72a4. New: the
branch `claude/project-thread-qwihg1-log-lines`. Counts, not times, so all runs went at once on a busy machine
(Linux x86_64, 4 cores), each with its own MinIO on localhost. No AWS.

| 100 s of trouble | writer, old | writer, new | reader, old | reader, new |
|---|---|---|---|---|
| `403`: every request is refused | 91 | 1 | 19 | 1 |
| down: the MinIO is killed | 52 | 1 | 13 | 1 |
| newer: a new manifest of a newer format every 5 s | the writer has stopped | the writer has stopped | 20 | 1 |

Source: `lines.json`. When the 403 ended, the new build printed one line for each server (`after it works again`).

Again, in about 75 s (or with 100 instead of 40, in about 2 minutes):

    python3 lines.py <old magpie-server> <new magpie-server> <minio> 40

Limits: one run per case, MinIO on localhost, default `--s3-refresh` (5 s) and `--s3-upload-interval` (10 s). The
reminder every 10 minutes was not reached here: only the unit tests of `crates/s3/src/trouble.rs` show it.
