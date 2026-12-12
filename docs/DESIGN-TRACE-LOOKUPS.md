# Finding a trace number on write

A late span must get the number already on the trace. F137 found no late spans in its load. The writer still made 2,122,342,050 dictionary probes.

## Choices

| Way | Work for a new id | Main cost |
|---|---|---|
| Existing dictionary lookup | One probe per traces segment | Grows with every segment |
| Keep all the ids | One exact lookup | Just the bytes of 86,524,311 ids of 32 bytes would take 2,768,777,952 bytes, before numbers and table space |
| Bloom filter per segment | Test each segment, then probe possible ones | A memory copy built from terms must scan the output of each merge. A saved copy needs another file on commit, merge, backup and restore |
| One growing Bloom filter per writer | Test each layer, then probe all segments only for a possible hit | A walk of the existing summary terms after open. An actual hit still probes every segment |

[Lucene](https://lucene.apache.org/core/10_5_2/codecs/org/apache/lucene/codecs/bloom/BloomFilteringPostingsFormat.html) saves a filter for low-frequency fields in a segment file. [RocksDB](https://github.com/facebook/rocksdb/wiki/RocksDB-Bloom-Filter) filters keys by sorted table. We chose the last row because a merge adds no id. We use layers as in [Redis](https://redis.io/docs/latest/develop/data-types/probabilistic/bloom-filter/) and eight words per block as in [Parquet](https://parquet.apache.org/docs/file-format/bloomfilter/). Our bit choices come from disjoint parts of one randomly keyed hash.

## Why a negative is safe

1. When the exact probes since the open reach one per 8 ids of the store, walk every raw `tr_id` term in the same traces searcher used for the exact lookup. Hash the same bytes that `terms().get(id.as_bytes())` would use. Include dead terms. Check the length of each walk. An error of a walk by the writer stops the write. An error in the thread gives exact lookups until close. No partial build can answer. Above 2^18 ids a thread of its own does the walk. Until it is done every id is looked up exactly, and the ids of summaries added meanwhile go into a second filter with the same hash. The two join before the first negative. A close, a purge or a failed store stops the thread and waits for it (at most 4,096 ids), so it holds no old file after them.
2. Before adding each summary in `Writer::commit_inner`, make its id positive. An id already positive stays so. No bit is cleared. An add that fails leaves at most an extra positive. A delete, drop, purge or merge can only remove ids or move them. The writer owns both the filter and the index writers.
3. A positive still needs the full id, a live posting and its number. A collision or a deleted id costs work. Neither supplies a number. A missing summary during repair still goes to the span index. Pending ids and the fact cache work as before.

## A stop at any step

The process loses the entire filter. There is no new durable step. A second stop during recovery follows the same rules.

| Last step | Next writer |
|---|---|
| Before the traces commit, even during a build or after setting bits | Start from the preceding commit. Apply complete log records as before. Unlogged writes can be lost under `Durability::None` |
| Traces committed, spans did not | Repair the summaries using the commit record. A stale id with no summary gets its number from spans. A half drop or bulk delete finishes on spans. Replay the remaining log |
| Both committed, before reload or log cleanup | Read the committed pair and skip covered log records |
| During a merge or purge | Use the segments in the published snapshot. Never reuse a filter from an older open |

Format 14 stays unchanged. Old and new 0.1.0 writers read the same indexes, payloads and log. Older writers do all dictionary probes. No import, new files or change to backups.

## What it costs

`crates/core/src/store/known.rs` allocates a 32-byte block per 16 insertions, or 2 bytes per slot. The first layer is 8 KiB. Each next layer is four times as large up to 32 MiB. Partial layers cost space. The block budget is 512 MiB per filter: one per writer, and a second one while a thread builds. A refused block allocation or a full budget drops the filter and restores exact lookup until close. After a commit with more than twice as many insertions as physical traces-index documents, discard it; the rule of one probe per 8 ids then starts a new build. A read-only store has no filter.

On a warm commit the filter makes zero file reads, writes and flushes. The build adds one sequential term walk per traces segment, touching each `tr_id` and its term info once. That can fault in mapped pages. There is no postings-list walk. Opening an uncached field reader can read the eight-byte postings header, as in the old exact path (Tantivy 0.27.0, `src/index/inverted_index_reader.rs`, `new`, and `src/termdict/fst_termdict/streamer.rs`, `advance`). The filter stores no strings. A batch temporarily keeps a second list of references for possible hits. The exact path for a hit is unchanged.

For N fresh ids and S segments, the baseline probes N × S times. If P ids test positive the writer probes P × S times. The fraction saved is 1 − P/N for any S above zero. The reduction is statistical. Reuse of deleted ids, a chosen set of false positives or fallback at the memory limit can give no saving. Rebuild latency, physical reads, throughput and small-commit latency need a quiet run.

## Count checks

[Real store, synthetic spans](../results/astra-trace-lookups/after-d534.txt) — 2,521 probes out of 240,640 possible across 40 commits, 2,048 of them in the first commit after the second reopen (exact until the rule starts the build). [Base](../results/astra-trace-lookups/before.txt) — 240,640 out of 240,640. The worst of the other 39 rows saved 99.41%. The first version, with the build inside the first write: [432 of 219,136](../results/astra-trace-lookups/after.txt). The small store walked two dictionaries with three terms on first use and none over the next 24 single-span commits.

[Filter alone](../results/astra-trace-lookups/filter.txt) — 86,524,311 distinct synthetic ids, 11 layers, 178,954,240 block bytes plus 440 bytes of headers and layer capacity, 2.068 bytes per id. No id lost. Of a further million fresh ids, 13,482 tested positive. This counts Rust capacities, excluding allocator overhead, mapping, temporary batch references and the one-term-at-a-time build. Added disk bytes per trace are zero. [Commands, limits and failure tests](../results/astra-trace-lookups/REPORT.md).
