# Repeated text, 2026-12-16

Measured with the F176 engine candidate (2ccb7398, documented at eedfe09e) on an Apple M5 laptop. Single loads with the default zstd9-b1048576 variant. The comparison includes two synthetic profiles and five real or derived profiles. The code lives in [the benchmark example](../../bench/magpie/examples/segment_codec/README.md).

* `*-on.json` and `*-off.json` contain the engine counts. `published` includes the named segment files in both indexes after the merges. `folder` sums regular file lengths. Neither is allocated disk usage. Each export matched the saved pieces-off reference by line count and multiset digest.
* Full history originally lacked query references. We built them with the commands in [the converter guide](../../bench/real/README.md). The query check for that on side is a second fresh load, `*-on-with-truth.json`. Its 398-byte difference from the first published total is kept separate.
* `*-final.json` contains aggregate values for each segment from the scratch formats. The executable SHA identifies the build before adding optional lookup timers. Directory budgets outside the page files are 24 bytes per document group and 16 bytes per segment. Mixed boundary blocks stay charged. No release file was rewritten.
* `summary.json` sums the rows. For each dataset, add the selected index and document gains, then subtract from the published on size for a projection. Negative gains are losses. These projections exclude any change to the term dictionaries or cost of production integration.

```sh
python3 bench/magpie/examples/segment_codec/check.py results/anu148-segment-codec
```

Reproduce using a fresh benchmark store per side. Set `MAGPIE_BENCH_PIECES` explicitly. Run ingest, the at-rest snapshot, merge, the export check and the query commands in order. Run extra on a separate copy of the synthetic store. Use the example and its cost script on the original closed on store. Never commit the underlying spans, stores or query texts.

The second executable adds `--instructions`. Each `*-instructions.json` lists three vectors of raw process instruction deltas per trial. Its normal output had to match every byte count of the prior build. No timing verdict follows from these counts.

```sh
python3 bench/magpie/examples/segment_codec/reads.py results/anu148-segment-codec
```
