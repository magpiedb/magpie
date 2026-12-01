# bench: the benchmark, data sets, other engines

Read the root `AGENTS.md` first. The contract: `bench/SPEC.md`. Rule 2 of the root file (a quiet machine) holds for every timed run. Commands: `docs/agents/commands.md` in the repo root.

```
bench/SPEC.md       the benchmark contract: 8 queries with known answers
bench/gen.mjs       makes data/<profile>/spans.ndjson + truth.json (data/ is not in git)
bench/real/         makes data/real-swe-smith, data/real-wildchat, and data/real-lmcache + data/real-lmcache-new (LMCache agentic traces: each model call with its whole message list, and the same runs with new messages only) from public data sets (real text)
bench/magpie/       the 8 queries through the Rust crate; also the "live" scenario
bench/node/run.mjs  the 8 queries through the Node package (checks only, writes nothing to results/)
bench/python/run.py the 8 queries through the Python package (checks only, writes nothing to results/)
bench/scale/        scale test: data generated in process, answers checked
bench/import/       the proof of `magpie-server import`: shuffle, import, 8 checks, every span equal, files per moment, peak memory; F40
bench/tenants/      what many tenants cost in one process (one store each, or one shared store); F25
bench/<engine>/     one harness per other engine (needs Docker for the servers)
bench/report.mjs    results/*.json -> results/TABLES.md
```

## The harness

`bench/magpie/run.sh` exits with 1 when an answer is wrong. Not live, it also runs Q12..Q23 after the extra load (not for the `real-*` profiles: they have no extra data). `RESULTS=<absolute dir>` writes the result file there instead of `results/` (for runs that are not results).

- In `bench/magpie` the variant `zstd` means zstd 3 with 16 KB blocks, not the default: a result file named `magpie-zstd-*` is not a result of the default settings. The default is `zstd9-b1048576`.
- A ratio of two medians of 7 warm runs moves by 5 to 15% from round to round for a query under 1 ms (F56, timed part). Before you call a query "5% slower", run five back-to-back rounds and read the best run of each round too.

## Generated data

`bench/gen.mjs` takes its words from `/usr/share/dict/words`. The data is the same on every run on one machine, but not across systems with another word list (macOS and Linux differ). The answers in `truth.json` always match the data made with them. All files in `results/` are from the macOS word list. On Debian or Ubuntu: `apt-get install wamerican`.

- The data of `bench/gen.mjs` (dev, small, heavy) has its traces at random times in file order: loading it is an import in random time order, and then every segment covers the whole time range (F28). For anything about time order (retention, time filters, merges) use the scale generator, which makes spans in time order like live traffic. `Store::segments` and `magpie-scale segments` show each segment's time range.
- The `heavy` text repeats inside a trace (72% at 1 KB chunks). In `real-swe-smith` a model call holds only the new messages.
- A new truth key in `bench/extra.mjs` must not call `rnd()`, or `extra.ndjson` changes. Check its sha256 before and after.
- A top-50 helper in `bench/extra.mjs` that compared with the last row pushed gave a wrong truth; `extra-verify.mjs` caught it. Run it after every change of `extra.mjs`.

## Real data sets

- A result file must never hold text of a real data set (a needle, a sample row, a preview): real chats and real agent runs are in `real-wildchat`, `real-swe-smith` and `real-lmcache`. Write a hash and the counts. Check new result files before the first commit: a commit that was pushed cannot be taken back. (also in the root file)
- `real-lmcache` is the data set where a model call holds its whole message list as recorded (96% of its text is a repeat); `real-lmcache-new` is the same runs with new messages only. The same spans are in both: results on them are not two independent measurements. The data set selects long runs, so do not read its repeat share as the average trace (F47).
- In the LMCache data the reply text is not a field: it is the assistant message in a later call's input. 2,548 of 24,880 calls have no output, and every root span output is empty. Its dates are made up and its file is not in time order.
- `convert.mjs` writes one or more data sets per run through `sink`/`emit`. After a change there, run the two old modes and compare the md5 of their four files with the ones on disk.

## Other places

- See `crates/core/docs/agent-pieces.md`: the bench steps of pieces.
- See `crates/core/AGENTS.md`: `magpiedb::internals` is not an API.
