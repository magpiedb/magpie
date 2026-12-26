# MCP get_trace: each block of a page unpacked once

- What: the MCP tool `get_trace`, a magpie-server of main `3a4a72a4` (old) against this change (new). Same store, same calls.
- Machine: a cloud VM, Linux, 4 cores. The counts were taken while other builds ran; the times below on the quiet machine (load 1).
- Data: made up (`compare.py`): 502 traces, one of 2,000 spans and one of 9.

```sh
python3 compare.py OLD NEW              # the same bytes, then times: under a minute
python3 compare.py OLD NEW --callgrind  # instructions of one call, under 2 minutes; needs valgrind
cargo test --release -p magpie-server --test mcp_trace -- --nocapture   # blocks unpacked
```

| One call | Old | New |
|---|---|---|
| 9 spans: instructions | 140.7 M | 30.2 M |
| 25 of 2,000 spans: instructions | 366.6 M | 33.5 M |
| 50 of 2,000 spans: instructions | 725.9 M | 45.9 M |
| 9 spans: p50 of 200 calls | 9.91 ms | 2.92 ms |
| 25 of 2,000 spans: p50 of 200 calls | 24.10 ms | 3.70 ms |
| 50 of 2,000 spans: p50 of 200 calls | 47.82 ms | 5.75 ms |
| 50 spans of one block: blocks unpacked | 51 | 2 |
| 50 spans in 9 segments, with pieces: blocks unpacked | 93 | 24 |
| the same: most bytes at one time | 6.05 MB | 6.04 MB |

The instructions are of the whole server process, in `run.txt`. The blocks and bytes are printed by the test. For the last two rows of the old code, the first check of the test was turned off.

Limits: one store of 1 MiB blocks (the default), warm files, one client. A page whose spans each have a block of their own gains less. Not measured: a store on S3.
