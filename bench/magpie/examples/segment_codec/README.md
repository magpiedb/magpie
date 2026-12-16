# Repeated-text storage experiment

Use a disposable closed benchmark store made with pieces enabled. This example writes scratch tables to anonymous temporary files and reads them back. It never installs a layout into Magpie. Inputs must be trusted, local and fully merged, with no deleted span documents. Use a single tenant.

```sh
cargo test --release -p magpie-bench --example segment_codec
cargo build --release -p magpie-bench --example segment_codec
# BIN is the release/examples/segment_codec executable. Python 3.14.
set -o pipefail
"$BIN" "$STORE" | python3 bench/magpie/examples/segment_codec/cost.py "$STORE"
```

## What is tested

* The word lists for phrase boundaries use the existing term order. Identical 32-position slots share a list of document IDs and slot numbers. Expansion must reproduce every original posting, including duplicate positions. A second layout switches a term to direct postings when it would need eight or more location pages.
* The document store groups serialized documents in segment order. Each group stops after reaching 64 MiB. Only chunks that match byte for byte in different traces enter its pool. Compare the result with plain recompression on the same groups. Both must reconstruct every document.
* Page targets are 16 KiB for search, 1 MiB for recipes and 128 KiB for payloads. A page ends after a whole record. A large list can therefore exceed its target.
* The cost script parses version 1 packed files and Tantivy's composite field directory. It counts a block only when it lies wholly within one boundary field. Mixed blocks and shared overhead stay in the projected total. Keep term dictionaries unchanged. Per-group directory cost is budgeted separately.

## Read experiment

On an idle Mac on AC, run `"$BIN" "$STORE" --reads`. The program writes aggregate sizes to stdout and nanosecond samples to stderr. A comparison rotates through three orders, checking every output outside the clock.

* For terms, compare the existing postings reader with fully decoded compact and hybrid tables. Sample the most frequent terms and a spread across the dictionary. This favors the prototypes and excludes cold page fetches.
* For documents, compare the existing store with decompressed cache disabled, plain repacking and sharing. Sample up to 16 per group. The OS cache may be warm. Many payload reads for a document can use the same decoded page.

This is a codec study. It does not implement durable publication, lazy query execution, bounded merge memory, remote reads, crash recovery or format upgrades. Keep the release default unchanged.

On macOS, use `--instructions` in place of `--reads` to count process instructions without timing. Each sample includes counter overhead. Compare total counts for identical samples within a trial. The columns are current, compact and hybrid for search, and current, plain repack and shared for documents.
