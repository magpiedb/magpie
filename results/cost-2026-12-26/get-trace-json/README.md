# The JSON of a big answer off the threads of the runtime, 2026-12-26

`GET /v1/traces/{id}` and the list answers wrote their JSON on a thread of the tokio runtime. Now the closure that reads the store writes it, on a blocking thread.

Old: commit `3a4a72a4`. New: this branch. Made-up text: a trace of 10,000 spans, 24.9 MB as JSON.

Machine: a cloud VM, 4 cores (Xeon 2.10 GHz), Linux. The runs of 2026-12-26 07:20 UTC (`time-quiet.jsonl`, `rss-quiet.jsonl`) had the machine alone. The older ones (`time.jsonl`, `rss.jsonl`, `rss-long.txt`) ran next to other builds (load 4 to 9).

| File | What | Command |
|---|---|---|
| `test.txt`, `planted.txt` | bytes allocated on the runtime's thread, new and old code (counts) | `cargo test --release -p magpie-server --test answers_off_the_runtime -- --nocapture` |
| `time.jsonl` | `/healthz` and an OTLP write during big reads, server on 1 core | `python3 time.py <old> <new>` (1 minute) |
| `rss.jsonl` | peak RSS, 6 fresh servers of each | `python3 rss.py <old> <new> [cores]` |
| `rss-long.txt` | peak RSS, longer, 8 clients | `python3 rss-long.py <old> <new>` |

## Times: p99 in ms, round 1 / round 2, quiet machine

| While another client reads | `/healthz` old | new | OTLP write old | new |
|---|---|---|---|---|
| nothing | 0.5 / 1.0 | 1.0 / 1.3 | 1.3 / 1.0 | 1.2 / 1.0 |
| the trace, 1 client | 41.2 / 38.4 | 4.6 / 5.2 | 42.5 / 39.3 | 5.7 / 5.9 |
| the trace, 4 clients | 171.1 / 173.9 | 7.5 / 8.2 | 180.8 / 175.4 | 20.8 / 21.7 |
| a list of 2,000 rows, 1 client | 4.7 / 4.2 | 4.7 / 4.9 | 5.8 / 6.0 | 5.4 / 5.7 |
| a list of 2,000 rows, 4 clients | 6.1 / 5.6 | 5.0 / 5.3 | 17.0 / 17.3 | 14.8 / 17.7 |

So the gain is for big traces; the lists show none on a quiet machine.

The same on a busy machine:

| While another client reads | `/healthz` old | new | OTLP write old | new |
|---|---|---|---|---|
| nothing | 4.9 / 4.4 | 4.4 / 5.8 | 5.4 / 5.5 | 5.1 / 6.4 |
| the trace, 1 client | 54.7 / 40.6 | 5.5 / 5.9 | 58.5 / 41.7 | 8.1 / 6.9 |
| the trace, 4 clients | 185.6 / 172.7 | 12.2 / 9.3 | 183.5 / 184.0 | 16.8 / 20.3 |
| a list of 2,000 rows, 1 client | 5.0 / 6.3 | 5.7 / 7.1 | 7.8 / 8.8 | 6.3 / 8.2 |
| a list of 2,000 rows, 4 clients | 13.9 / 9.3 | 6.0 / 8.6 | 22.6 / 20.2 | 13.3 / 13.6 |

`time.py` first compares the SHA-256, status and content type of 8 answers (a 404 and a 400 too): all the same.

## Memory

- Bytes asked for at the peak of one read (a body of 2.7 MB): 2.48 times the body before, 1.83 now. Each span is freed once it is written.
- Peak RSS on a quiet machine, 1 core, medians of 6 servers: one client 151 MB before and 148 now, four clients 354.5 and 359.5 (`rss-quiet.jsonl`): no difference.
- On a busy machine it was mixed, because glibc keeps freed memory per thread. On 4 cores the medians are lower. On 1 core they are lower or higher: one client 157.5 MB before and 194 now in `rss.jsonl` (about 150 or about 195 by server), four clients 353.5 and 348.
- With 8 clients on 1 core the end of the run was 611 to 618 MB before, 600 to 653 now.

## Not measured

macOS, a store on S3 (no MinIO here), real text.
