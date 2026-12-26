# The span ids of a page: one walk of the dictionary per segment

`trace_spans` and `search_query` read the span id (and the trace id) of each row with a look-up of its own. Each look-up unpacked a block of the column's dictionary. Now the ids of one segment and one column are read in one walk.

- Before: commit 3a4a72a4. After: this branch. Same store, same answers (a hash of the whole page; `run.sh` stops on a difference).
- Machine: 4 shared cores, Intel Xeon 2.10 GHz, Linux, rustc 1.100.1, valgrind 3.22.0.
- Store: 800,019 spans of synthetic text, ids of 16 random hex digits, 5 segments (42,198 to 236,299 spans).

## Instructions of one call (`count.txt`)

| Page | Before | After |
|---|---|---|
| the tree of a trace, 9 spans | 7.62 M | 7.61 M |
| 50 spans | 10.81 M | 10.38 M |
| 2,000 spans | 161.0 M | 38.4 M |
| 2,000 spans, `-middle` | 162.8 M | 80.8 M |
| search in one trace, 9 spans | 2.28 M | 1.67 M |
| 50 spans | 13.41 M | 8.99 M |
| 1,000 spans | 151.7 M | 19.4 M |
| 1,000 spans, `-middle` | 146.8 M | 47.7 M |
| search of a kind, 1,000 spans | 148.4 M | 26.0 M |
| list of 50 traces (not changed: reads the terms) | 8.86 M | 8.84 M |

`-middle`: a trace written in the middle of the load. The more other ids a segment has, the fewer ids of the page share a block, and the smaller the gain. A segment with many millions of spans was not measured.

## Times (`time-busy-machine.txt`)

2,000 spans: 37 ms before, 5 ms after (`-middle`: 37 and 16 ms). Search of 1,000 in one trace: 35 and 3 ms (`-middle`: 35 and 11 ms). Best of 100 calls. The machine was shared with other work: a hint, not a result.

## Run it

In a checkout of each version:

```sh
cp results/cost-2026-12-26/trace-ids/ids.rs crates/core/examples/   # make the folder first
cargo build --release -p magpiedb --example ids
```

Then `run.sh count|time <old binary> <new binary>`, about a minute each.

Limits: one machine, one shape of ids, files in memory, one thread per call.
