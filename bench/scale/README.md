# magpie-scale

Scale test for the Magpie store. Spans are generated in process (no big file on disk), and the true answers of
the 8 SPEC queries (plus Q9, Q10, Q11) are computed while generating, so a run at 100 GB can still be checked.

Public reference points:
- Braintrust full-text benchmark: 3,925,153 spans of 25 KB (~98 GB), phrase search in 240 ms.
- Braintrust customer slice: 6.4 M spans of 45 KB.
- LangSmith customers: hundreds of millions of events per day, about 1,000-3,500 per second per customer.

## Run

```
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
cargo build --release -p magpie-scale
B=target/release/magpie-scale

$B gen-only --spans 1000000 --span-bytes 1000              # generator speed alone
$B run --spans 3925153 --span-bytes 25000 --name braintrust-25k --keep
$B run --spans 100000000 --span-bytes 1000 --name 100m-1k --keep
$B run --name braintrust-25k --spans 3925153 --span-bytes 25000 --query-only   # same flags + --seed as the ingest
$B run --spans 20000 --span-bytes 5000 --verify            # brute-force check of the generator truth (<= 200 MB raw)
```

Flags (defaults): `--spans` 100000, `--span-bytes` 1000 (mean input+output per span), `--spans-per-trace` 12 (mean, 2..3K),
`--users` 1000000, `--store` bench/scale/work/NAME, `--name` SPANSxBYTES, `--threads` 8, `--cluster`, `--heap-mb` 1024,
`--commit-mb` 256, `--max-rss-gb` 6, `--min-free-disk-gb` 25, `--keep`, `--query-only`, `--out` results/scale-NAME.json,
`--interleave W` (W traces in flight, default 0), `--seed` 1, `--verify`, `--disk-factor` 1.5, `--conc-secs` 20, `--conc-threads` 8.
Run from the repo root. Exit code 1 if any check fails.

## Data

Vocabulary of 50,000 synthetic words, Zipf-like. Needles (not in the vocabulary): RARE (~1 span in 100,000, at least ~40
planted), COMMON (~1 in 40), PHRASE `zqalpha zqbeta zqgamma` and its reversed DECOY (~1 in 30,000, at least ~30 planted).
Planting is calibrated so the rate counts spans that contain the needle, copies in later LLM inputs included. The truth
is read from the final text of every span. The result JSON has the real counts under `truth`.

## Safety

- Before start: free disk must be >= `--disk-factor` (1.5) x expected raw bytes + `--min-free-disk-gb`. Else exit, nothing written.
- A watchdog checks every 0.5 s. Free disk below the limit, RSS above `--max-rss-gb`, or Ctrl-C: delete the store, exit 3.
  (`--query-only` never deletes a store.)
- Bytes in flight between generator and writer: 128 MB. The store is deleted at the end unless `--keep`.
- A store dir that already exists and is not empty is refused.
