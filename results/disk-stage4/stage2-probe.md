# Magpie disk Stage 2 probe — complete envelopes and real query reads

2026-12-04, Apple M5, arm64, 24 GiB RAM, AC power. Offline, nice 15 (or lower scheduling priority), busy shared machine. No repository edits, Docker, network requests, or publishable performance benchmark. Tantivy 0.27.0, default FST dictionaries, zstd 1.5.7.

## Verdict: GO WITH LIMITS

Prototype **16 KiB, zstd level 1, `.idx` + `.pos` only, a 16 MiB decoded-block LRU**. Keep `.term`, `.fast`, `.store`, fieldnorms, deletions and metadata in their original representations. The exact replacement-file savings are **46,380,788 bytes on small** and **48,134,847 bytes on real-wildchat**. A 64 MiB block cache bought no further decode reduction for this selected layout in these traces.

The limit is first-query latency: the worst observed decode workload plus estimated assembly cost is **+5.266 ms**, small Q3.r0; its five-batch decode / copy component range is 2.223–8.622 ms. The worst repeat has **0.004 ms of estimated assembly work and zero decompression**. These are added CPU-work estimates, **not measured end-to-end latency deltas or a bound on total wrapper overhead**. Cache lookup/synchronization, block allocation, envelope metadata validation and changed physical I/O remain unmeasured. A builder must accept the cold costs below and then run a quiet integrated comparison before claiming speed parity. This does **not** establish the strict “every cold and warm query stays within noise” result.

**NO-GO for wrapping all four file types with only a block cache.** On small, repeated `.fast` range assembly alone is estimated at 8.745 seconds per text query, even with a 64 MiB block cache. On real-wildchat it is about 1.556 seconds. Leaving the fast files plain removes that new copying. Compressing `.term` also converts lazily loaded mmap-backed FST/TermInfo slices into retained decompressed memory. A cache of complete contiguous ranges could change these results; it is a different memory/lifetime design and was not implemented or credited here.

## What was measured and which snapshots

The scratch crate depends read-only on `crates/core` at **cef1f2c428e80660c2678431b15a2b1ba5a4164a**. `Store::open_on` receives two read-only tracing Directories, wrapping `MmapDirectory` handles; every successful `FileHandle::read_bytes` call records filename, logical start/end and phase. Atomic metadata reads are logged separately. Writers and mutations are refused; the offline immutable fixture adapter supplies a no-op meta lock and no watches. Each query gets a fresh Store, then runs three times. Q4 runs the benchmark’s 20 traces on each repetition. There is no result cache in the probe.

The prior report’s small-on and real-wildchat-on snapshots were present initially. All 304 original envelopes were written and verified. Those source folders disappeared during the first tracing attempt. That attempt was discarded. The retained original-envelope matrix is in the appendix. Both datasets were then rebuilt under this scratch directory by the existing `bench/magpie/src/main.rs` ingest command, compiled through an outside-git Cargo manifest. `run.sh` itself hardcodes a repository `index/` output, so its underlying ingest command was used directly to honor the no-repository-writes constraint. Settings: `MAGPIE_BENCH_PIECES=1`, `zstd9-b1048576`, normal merge policy, no extra load. Loader timing fields are ignored. The byte, range and timing tables below all use these same replacement snapshots; none mixes old snapshot savings with new query ranges.

| Dataset | Span documents | Span / trace segments | All folder file lengths | Selected files | Input SHA-256 |
| --- | --- | --- | --- | --- | --- |
| small | 809,982 | 3 / 3 | 514,404,102 | 24 | `52685f776eded145a9ceef9c7269927b6b57158027bd4cecaa2f7a538abaf2d9` |
| real-wildchat | 454,445 | 7 / 6 | 578,921,381 | 52 | `42b092e6de04ba1cce1ee79a1c8e5841a79cdfa3f62ee7086a7df9ba9d020bb3` |

Both commit payloads report schema 12. Every selected file belongs to a segment in the current live manifest. Every source file’s bytes, SHA-256, length, allocation and mtime are unchanged between the pre-probe and post-probe inventories. Source data were only read. All candidate totals are **file lengths**, not APFS allocation, live-writer/WAL cost, object-store cost, or peak compaction disk. The candidate folder total substitutes actual envelope lengths for original file lengths; a compressed Store was not opened through an integrated decoder.

Correctness: **48/48 Q1–Q8 executions passed truth checks**. Q4 compared every reference field, including complete input/output, for 120 trace fetches. The 18 supplemental executions were repeat-consistent by answer hash; they have no independent full-scan oracle here. P1 is the first two whitespace components of the benchmark phrase; C1 is a prefix substring of COMMON (`max(3, floor(character_count/2))` characters); C2 is contains of the complete benchmark phrase. Query needles and result text are never written; parameters and answers are SHA-256 hashes and counts.

The ordered logs contain 45,519,773 range/atomic-read events. Compact logs retain every event as a little-endian u32 range ID in phase order, with a range dictionary and SHA-256 for each stream. They are not sampled.

## Complete envelope v1, physically written

All numbers below include the following serialized format, not an overhead allowance. The original Tantivy file, including its own footer, is the logical byte stream.

| Region | Exact layout |
| --- | --- |
| Header, 64 bytes | Little endian: magic[8] BIDXENV1; version u32=1; header bytes u32=64; logical length u64; block size u32; entry size u32=24; block count u64; table offset u64=64; data offset u64; reserved u32=0; CRC32 u32 of the preceding 60 bytes. |
| Block table, 24 × N bytes | Each entry: absolute physical offset u64; stored length u32; logical block length u32; CRC32 of logical block u32; flag u32 (0 raw, 1 zstd). |
| Payload | Independent blocks, sequential with no gaps. Use zstd only when compressed length + 24 < raw length; otherwise retain raw bytes. This conservative threshold charges an entry even though raw blocks also need it. No compression dictionary. |
| Footer, 96 bytes | Magic[8] BIDXEND1; physical file length u64; logical length u64; block count u64; SHA-256[32] of complete logical bytes; SHA-256[32] of header plus block table. |

Total framing is **160 + 24N bytes/file**. The reader checks magic/version, lengths, block count, table size, offsets, flags, last-short-block length, no gaps/overlaps/trailing bytes, metadata hash, block checksums, and full-file hash on full decode. Every saved envelope was reopened, fully decoded, compared byte-for-byte and hash-for-hash with its source; first-byte, crossing-block, end-of-file and empty range reads were checked. Each file also refused a corrupted header, table, payload, footer and truncation: **304 full round trips, 1,520 rejection checks** for the replacement matrix, independently of the same counts for the originals. This is an offline format probe, not a production crash/concurrency test.

The binary envelope fixtures necessarily retain lossless index content and stay private under the scratch directory. Reports/logs/JSON/CSV contain hashes, counts, sizes, offsets and schema/file names only; no corpus snippets, needles, previews or returned IDs.

## Exact bytes, both indexes combined

| Dataset | Original .idx | Original .pos | Original .term | Original .fast |
| --- | --- | --- | --- | --- |
| small | 178,881,427 | 76,405,926 | 37,519,499 | 35,380,661 |
| real-wildchat | 127,923,054 | 133,158,772 | 62,616,087 | 24,809,158 |

| Dataset | Block / level | .idx envelope | .pos envelope | .term envelope | .fast envelope | All four envelope bytes | All four saved bytes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| small | 16 KiB / 1 | 137,134,921 | 71,771,644 | 27,154,494 | 31,326,104 | 267,387,163 | 60,800,350 |
| small | 16 KiB / 3 | 138,166,573 | 70,898,796 | 26,863,346 | 30,742,253 | 266,670,968 | 61,516,545 |
| small | 64 KiB / 1 | 135,655,985 | 71,623,563 | 27,091,906 | 31,215,916 | 265,587,370 | 62,600,143 |
| small | 64 KiB / 3 | 136,177,421 | 71,230,101 | 26,321,166 | 30,985,811 | 264,714,499 | 63,473,014 |
| real-wildchat | 16 KiB / 1 | 92,582,264 | 120,364,715 | 46,594,133 | 22,721,531 | 282,262,643 | 66,244,428 |
| real-wildchat | 16 KiB / 3 | 93,083,723 | 119,916,610 | 46,216,181 | 22,618,264 | 281,834,778 | 66,672,293 |
| real-wildchat | 64 KiB / 1 | 91,744,446 | 120,471,745 | 46,567,499 | 22,866,557 | 281,650,247 | 66,856,824 |
| real-wildchat | 64 KiB / 3 | 91,673,755 | 120,076,140 | 45,480,555 | 22,705,522 | 279,935,972 | 68,571,099 |

Per-index/per-file hashes, raw/zstd block counts and exact framing are in `stage2-envelope-manifest.json`. The chosen selective layout has:

| Dataset | Saved .idx | .pos | Net saved | Replacement folder bytes | Whole-folder reduction | New envelope framing |
| --- | --- | --- | --- | --- | --- | --- |
| small | 41,746,506 | 4,634,282 | 46,380,788 | 468,023,314 | 9.02% | 376,032 |
| real-wildchat | 35,340,790 | 12,794,057 | 48,134,847 | 530,786,534 | 8.31% | 386,936 |

At 16 KiB, level 1 saves 158,804 / 53,354 more combined postings+positions bytes than level 3 on small / real-wildchat. At level 1, moving to 64 KiB saves another 1,627,017 / 730,788 bytes but increases sparse-read amplification. Timing samples overlap; level/block selection is not based on a small noisy timing difference. There are no F74 field drops in these numbers, no sstable switch, and no additional compression layer on `.store`.

## Read amplification: selected .idx/.pos layout

“Logical” sums all `read_bytes` requests, including repeats. “Blocks” is the distinct block footprint of the query. “Decoded” is actual zstd output bytes on cache misses after the open phase, including any repeat misses, under a 16 MiB byte-accounted LRU; raw blocks are excluded. Raw-block validation is included in the time tables. Both block sizes below use level 1. Q4.T00 is the first of the 20 trace fetches; every trace is available separately in the CSV.
### small

| Query | Logical bytes | Blocks 16 KiB | Decoded bytes 16 KiB | Blocks 64 KiB | Decoded bytes 64 KiB |
| --- | --- | --- | --- | --- | --- |
| Q1 | 1,149,231 | 71 | 1,163,264 | 25 | 1,638,400 |
| Q2 | 1,173,001 | 72 | 1,179,648 | 25 | 1,638,400 |
| Q3 | 1,155,694 | 80 | 1,310,720 | 31 | 2,031,616 |
| Q4 | 35 | 4 | 65,536 | 4 | 262,144 |
| Q5 | 344 | 6 | 98,304 | 5 | 262,144 |
| Q6 | 5,106 | 5 | 81,920 | 5 | 262,144 |
| Q7 | 23,261 | 7 | 114,688 | 5 | 262,144 |
| Q8 | 1,331,683 | 87 | 1,425,408 | 31 | 2,031,616 |
| P1 | 1,153,445 | 78 | 1,277,952 | 31 | 2,031,616 |
| C1 | 1,173,080 | 72 | 1,179,648 | 25 | 1,638,400 |
| C2 | 1,160,221 | 80 | 1,310,720 | 31 | 2,031,616 |

### real-wildchat

| Query | Logical bytes | Blocks 16 KiB | Decoded bytes 16 KiB | Blocks 64 KiB | Decoded bytes 64 KiB |
| --- | --- | --- | --- | --- | --- |
| Q1 | 324,744 | 65 | 1,064,960 | 31 | 2,031,616 |
| Q2 | 54,682 | 23 | 376,832 | 15 | 983,040 |
| Q3 | 326,631 | 74 | 1,212,416 | 40 | 2,621,440 |
| Q4 | 58 | 8 | 131,072 | 8 | 524,288 |
| Q5 | 454 | 12 | 180,224 | 11 | 458,752 |
| Q6 | 62,134 | 24 | 393,216 | 16 | 983,040 |
| Q7 | 48 | 6 | 81,920 | 6 | 131,072 |
| Q8 | 329,972 | 74 | 1,212,416 | 39 | 2,555,904 |
| P1 | 325,984 | 74 | 1,212,416 | 40 | 2,621,440 |
| C1 | 329,926 | 67 | 1,097,728 | 33 | 2,162,688 |
| C2 | 327,894 | 74 | 1,212,416 | 40 | 2,621,440 |

The cache model replays the ordered events. It admits compressed blocks by raw byte length and evicts exact LRU blocks. Raw blocks remain mmap-backed, with one validation bit per immutable block. The optimized range-recency implementation matched literal block LRU for 100,000 deterministic random prefixes, including ranges larger than the cache. It does not cache query results. The selected layout’s maximum observed cache occupancy is 1,515,577 / 1,411,810 bytes; 16 and 64 MiB therefore have identical miss sets in this selected workload. This is an observed working set, not a general bound.

## Per-query added CPU work: chosen 16 KiB / level 1

Five timed batches replayed the **exact cache-miss block multiset** from each phase, using real compressed frames and a reused Rust zstd context/buffer. Decode-only and decode+CRC were measured separately. Each block was validated before its timing was accepted. There are 463 distinct replay jobs across both block sizes, both levels, both capacities and both file-selection modes; equivalent jobs are shared. Replays group by file/block, rather than recreating concurrent I/O scheduling. Encoded input is warm; no OS cache was cleared. “Cold” means a newly opened reader and cold block cache followed by that first query; it does not mean a cold SSD.

Tantivy requires contiguous `OwnedBytes`. A read contained in one block can return a retained slice; an all-raw contiguous span can remain mmap-backed. Other reads spanning blocks must be assembled in the modeled block-only design. Actual request lengths were measured with allocate/copy/free (five batches × eight repetitions) using real source slices, then weighted by the observed request counts. The assembly term is an extrapolation of those copy measurements, not an integrated compressed-query timing. To avoid favoring a noisy faster arm, “added” uses the larger of the separately measured decode-only and decode+CRC medians, plus assembly. A checksum arm appearing faster than decode alone is busy-machine noise, not a checksum speedup. Output-buffer allocation per decode, cache lookups/locks, header/table SHA validation and I/O savings or penalties are not included.
### small — milliseconds

| Query | Cold decode only | Cold decode + CRC | Cold added, 16 / 64 MiB cache | Repeat added, 16 / 64 MiB cache | 64 KiB blocks: cold / repeat |
| --- | --- | --- | --- | --- | --- |
| Q1 | 2.043 | 2.011 | 2.045 / 2.045 | 0.002 / 0.002 | 3.948 / 0.000 |
| Q2 | 1.315 | 1.620 | 1.622 / 1.622 | 0.002 / 0.002 | 2.836 / 0.000 |
| Q3 | 5.264 | 1.469 | 5.266 / 5.266 | 0.002 / 0.002 | 2.599 / 0.000 |
| Q4 | 0.055 | 0.056 | 0.056 / 0.056 | 0.000 / 0.000 | 0.367 / 0.000 |
| Q5 | 0.069 | 0.070 | 0.070 / 0.070 | 0.000 / 0.000 | 0.334 / 0.000 |
| Q6 | 0.058 | 0.059 | 0.059 / 0.059 | 0.000 / 0.000 | 0.165 / 0.000 |
| Q7 | 0.118 | 0.121 | 0.121 / 0.121 | 0.000 / 0.000 | 0.178 / 0.000 |
| Q8 | 2.403 | 1.531 | 2.407 / 2.407 | 0.004 / 0.004 | 2.511 / 0.003 |
| P1 | 2.309 | 1.989 | 2.311 / 2.311 | 0.002 / 0.002 | 2.599 / 0.000 |
| C1 | 3.317 | 3.215 | 3.319 / 3.319 | 0.002 / 0.002 | 3.948 / 0.000 |
| C2 | 5.264 | 1.469 | 5.266 / 5.266 | 0.002 / 0.002 | 2.599 / 0.000 |

Q4 over all 20 trace fetches: added-work median 0.015 ms, maximum 0.056 ms. Repeat Q4 decode/copy work is zero at the shown precision. The benchmark reports a per-trace median; the 20 calls were not mislabeled as one lookup.

### real-wildchat — milliseconds

| Query | Cold decode only | Cold decode + CRC | Cold added, 16 / 64 MiB cache | Repeat added, 16 / 64 MiB cache | 64 KiB blocks: cold / repeat |
| --- | --- | --- | --- | --- | --- |
| Q1 | 1.530 | 1.689 | 1.690 / 1.690 | 0.000 / 0.000 | 2.202 / 0.000 |
| Q2 | 0.338 | 0.324 | 0.338 / 0.338 | 0.000 / 0.000 | 1.224 / 0.000 |
| Q3 | 1.645 | 2.171 | 2.171 / 2.171 | 0.000 / 0.000 | 2.713 / 0.000 |
| Q4 | 0.105 | 0.106 | 0.106 / 0.106 | 0.000 / 0.000 | 0.543 / 0.000 |
| Q5 | 0.129 | 0.126 | 0.129 / 0.129 | 0.000 / 0.000 | 0.308 / 0.000 |
| Q6 | 0.331 | 0.330 | 0.333 / 0.333 | 0.001 / 0.001 | 0.870 / 0.000 |
| Q7 | 0.053 | 0.054 | 0.054 / 0.054 | 0.000 / 0.000 | 0.117 / 0.000 |
| Q8 | 1.240 | 1.270 | 1.271 / 1.271 | 0.000 / 0.000 | 3.511 / 0.000 |
| P1 | 1.645 | 2.171 | 2.171 / 2.171 | 0.000 / 0.000 | 2.713 / 0.000 |
| C1 | 1.281 | 1.567 | 1.567 / 1.567 | 0.000 / 0.000 | 2.606 / 0.000 |
| C2 | 1.645 | 2.171 | 2.171 / 2.171 | 0.000 / 0.000 | 2.713 / 0.000 |

Q4 over all 20 trace fetches: added-work median 0.016 ms, maximum 0.106 ms. Repeat Q4 decode/copy work is zero at the shown precision. The benchmark reports a per-trace median; the 20 calls were not mislabeled as one lookup.

Every nonzero cold row is a predicted regression unless physical I/O savings offset it; those offsets were not measured. In particular, cold Q4–Q7 add roughly 0.054–0.331 ms, material for small metadata/lookup queries. The text-query costs are the per-row estimates above; their worst case is the headline estimate. Repeats of the selected layout have no decode misses here, but “zero decode” is not a proof of zero extra wrapper cost. Busy-machine samples vary substantially; the headline gives the component range of the worst selected row. The per-row component minima/maxima and both independent timing arms remain in the CSV and raw timing JSON. These ranges are not confidence intervals or latency percentiles. Instrumented query durations are retained in `answers.json` for context only; they are not a fair timing baseline, and no percentage regression is claimed from them.

All 3,232 phase/configuration rows—including 64 KiB, level 3 and every Q4 trace—are in the two summary CSV/JSON files. The exact block-miss maps are in the work files. Block-level decode/CRC samples are retained independently of the query replay samples.

## Why the full four-part layout fails this speed goal

| Dataset / example | Logical bytes, all four | Assembly bytes | Cold zstd decoded bytes, 16 / 64 MiB | Cold added ms, 16 / 64 MiB | Repeat added ms, 16 / 64 MiB |
| --- | --- | --- | --- | --- | --- |
| small Q1 | 472,621,711,716 | 471,947,014,744 | 7,798,784 / 7,798,784 | 8753.715 / 8753.715 | 8744.697 / 8744.697 |
| real-wildchat Q1 | 108,306,586,453 | 107,661,904,264 | 34,684,928 / 34,652,160 | 1601.925 / 1616.795 | 1556.387 / 1555.953 |

### Full four-part envelope — small

Level 1. The time columns use 16 KiB blocks; slash pairs in time columns compare 16 / 64 MiB cache capacities. Read/decode footprint slash pairs compare 16 / 64 KiB blocks at a 16 MiB cache. Q4 is its first trace.

| Query | Logical bytes | Blocks 16 / 64 KiB | Decoded bytes 16 / 64 KiB | Cold added ms, cache 16 / 64 | Repeat added ms, cache 16 / 64 |
| --- | --- | --- | --- | --- | --- |
| Q1 | 472,621,711,716 | 898 / 242 | 7,798,784 / 8,978,432 | 8753.715 / 8753.715 | 8744.697 / 8744.697 |
| Q2 | 472,649,672,610 | 1,574 / 411 | 9,633,792 / 11,010,048 | 8755.237 / 8755.237 | 8745.415 / 8745.415 |
| Q3 | 472,621,718,179 | 907 / 248 | 7,946,240 / 9,371,648 | 8754.625 / 8754.625 | 8744.697 / 8744.697 |
| Q4 | 5,830,416 | 362 / 96 | 3,751,936 / 4,194,304 | 3.914 / 3.914 | 0.051 / 0.051 |
| Q5 | 6,090,088 | 261 / 77 | 851,968 / 1,835,008 | 0.837 / 0.837 | 0.094 / 0.094 |
| Q6 | 339,422 | 31 / 20 | 458,752 / 1,048,576 | 0.427 / 0.427 | 0.003 / 0.003 |
| Q7 | 6,358,877 | 271 / 79 | 983,040 / 1,966,080 | 0.975 / 0.975 | 0.097 / 0.097 |
| Q8 | 472,625,138,603 | 915 / 248 | 8,077,312 / 9,371,648 | 8756.417 / 8756.417 | 8744.751 / 8744.751 |
| P1 | 472,621,715,930 | 905 / 248 | 7,913,472 / 9,371,648 | 8756.089 / 8756.089 | 8744.697 / 8744.697 |
| C1 | 472,621,735,565 | 899 / 242 | 7,815,168 / 8,978,432 | 8755.040 / 8755.040 | 8744.697 / 8744.697 |
| C2 | 472,621,722,706 | 907 / 248 | 7,946,240 / 9,371,648 | 8754.625 / 8754.625 | 8744.697 / 8744.697 |

### Full four-part envelope — real-wildchat

Level 1. The time columns use 16 KiB blocks; slash pairs in time columns compare 16 / 64 MiB cache capacities. Read/decode footprint slash pairs compare 16 / 64 KiB blocks at a 16 MiB cache. Q4 is its first trace.

| Query | Logical bytes | Blocks 16 / 64 KiB | Decoded bytes 16 / 64 KiB | Cold added ms, cache 16 / 64 | Repeat added ms, cache 16 / 64 |
| --- | --- | --- | --- | --- | --- |
| Q1 | 108,306,586,453 | 2,246 / 599 | 34,684,928 / 36,765,696 | 1601.925 / 1616.795 | 1556.387 / 1555.953 |
| Q2 | 15,712,001,684 | 974 / 271 | 13,418,496 / 14,680,064 | 236.516 / 236.516 | 222.389 / 222.389 |
| Q3 | 108,306,588,340 | 2,255 / 608 | 34,832,384 / 37,421,056 | 1613.016 / 1626.827 | 1556.624 / 1555.953 |
| Q4 | 5,188,991 | 329 / 94 | 4,800,512 / 5,570,560 | 6.581 / 6.581 | 0.013 / 0.013 |
| Q5 | 4,897,380 | 266 / 87 | 1,376,256 / 2,555,904 | 0.725 / 0.725 | 0.075 / 0.075 |
| Q6 | 2,630,373 | 218 / 106 | 2,097,152 / 4,325,376 | 2.121 / 2.121 | 0.042 / 0.042 |
| Q7 | 3,303,978 | 204 / 69 | 606,208 / 1,376,256 | 0.455 / 0.455 | 0.047 / 0.047 |
| Q8 | 108,306,592,682 | 2,256 / 607 | 34,848,768 / 37,683,200 | 1601.109 / 1599.900 | 1556.387 / 1555.953 |
| P1 | 108,306,587,693 | 2,255 / 608 | 34,832,384 / 37,421,056 | 1613.016 / 1626.827 | 1556.624 / 1555.953 |
| C1 | 108,306,591,635 | 2,248 / 601 | 34,717,696 / 36,896,768 | 1606.579 / 1598.848 | 1556.387 / 1555.953 |
| C2 | 108,306,589,603 | 2,255 / 608 | 34,832,384 / 37,421,056 | 1613.016 / 1626.827 | 1556.624 / 1555.953 |

On small Q1 there are 1,021,128 `.fast` reads totaling 472,613,286,667 logical bytes. This is repeated access to a small set of mapped column ranges, **not 472 GB of disk traffic**. Tantivy column handles call `read_bytes` for the whole column on each open; the current mmap Directory returns a cheap view. A decompressed block cache alone cannot return those multi-block views contiguously without copying. Its hit rate therefore hides the dominant new work. Do not extrapolate these exact counts to a different core/search implementation: they are from the recorded commit and pieces-on fixtures.

## Open work and decompressed FST memory

At `Store::open_on`, prefetch reads one byte at the tail of each segment file, then Tantivy reads its component footers, composite directories, column dictionary metadata, deletion bytes and document-store offsets. These traces read **zero FST payload bytes at open**. Per-field inverted-index readers are initialized lazily; the first query pays their FST and TermInfo loads. `open_on` adds tail prefetch relative to the local path; the figures below include it. A parallel prefetch changes elapsed time, so open decode figures are serialized CPU work, not measured open-delay predictions. Envelope header/table/footer I/O and SHA validation are additional.

| Dataset | Total logical open bytes | Selected logical open bytes | Selected zstd decoded bytes | Selected decode+CRC ms | All-four decode+CRC ms |
| --- | --- | --- | --- | --- | --- |
| small | 93,497 | 3,484 | 90,169 | 0.104 | 0.130 |
| real-wildchat | 109,855 | 6,256 | 199,394 | 0.166 | 0.258 |

| Dataset / open part | Logical bytes |
| --- | --- |
| small .json | 57,629 |
| small .del | 12,053 |
| small .fast | 856 |
| small .fieldnorm | 600 |
| small .idx | 1,801 |
| small .pos | 1,683 |
| small .store | 17,102 |
| small .term | 1,773 |
| real-wildchat .json | 60,486 |
| real-wildchat .fast | 1,857 |
| real-wildchat .fieldnorm | 1,300 |
| real-wildchat .idx | 3,240 |
| real-wildchat .pos | 3,016 |
| real-wildchat .store | 21,137 |
| real-wildchat .term | 3,197 |
| real-wildchat .del | 15,622 |

| Dataset | All-field FST bytes | All-field TermInfo bytes | FST bytes used by this suite | TermInfo bytes used by this suite |
| --- | --- | --- | --- | --- |
| small | 32,138,319 | 5,376,581 | 5,311,240 | 1,971,904 |
| real-wildchat | 47,936,600 | 14,671,855 | 21,406,166 | 11,071,671 |

These are exact serialized decompressed payload lengths, not measured RSS or physical footprint. FST maps and TermInfo byte arrays stay owned by cached `InvertedIndexReader`s until their segment readers are released. Evicting their source blocks from the Directory LRU does not free those assembled arrays. With a compressed `.term`, charge the FST and TermInfo payloads above **in addition to** cache occupancy, temporary assembly, metadata and allocator overhead; they are not contained by a 16/64 MiB block-cache limit. The suite union assumes its fields are used on one reader; each measured query actually opened a fresh reader. Per-phase retention is in `stage2-fst-*.json`. Leaving `.term` plain preserves Tantivy’s existing mmap-backed ownership instead of adding these decompressed heap copies.

## Builder rules and next decision gate

1. Begin with 16 KiB/zstd 1 for `.idx`/`.pos`; passthrough `.term`/`.fast`/`.store` and other files. Do not infer that recompressing already-compressed columns or stores is free. The byte tables include all raw-block fallbacks and framing.
2. Use one byte-accounted 16 MiB LRU for the tested store view, keyed by immutable file generation and block. Coordinate concurrent misses so one block is not decoded repeatedly. Count retained `OwnedBytes` and assembly allocations separately: eviction of a cache entry does not invalidate or free a slice still held by Tantivy. Account for simultaneous readers/tenants globally; 16 MiB here is a block-cache limit, not a process-memory bound.
3. Expose exact logical lengths and unchanged byte ranges, including short and cross-block reads, tail prefetch, footer/checksum readers and async reads if a caller uses them. Reuse codec contexts and buffers. Return slices for single blocks, avoid copying raw contiguous spans, and fail closed on invalid metadata/checksums/decode length. Large multi-block reads need explicit admission and lifetime accounting.
4. Treat this as a storage-format transition: update compatibility checks and every local/read-only/S3/export/repair opener before publication. Build immutable outputs, preserve old open handles through merge/GC, and publish only after the original durability ordering is satisfied. Do not replace an opened file in place. No persisted uncompressed shadow cache may be omitted from disk totals.
5. The accepted limit is the measured first-query/open decode work above. Before a default release, run an integrated Directory against an identical-memory mmap baseline on a quiet machine, including cold/first Q4–Q7 and phrase/contains, repeated/cache-churn/mixed queries, new segments, refresh and multiple tenants. Require equal answers and compare per-query distributions; benchmark cache locks and assembly, not just zstd. Merge/ingest cost, peak disk, crash recovery and S3 remain untested in this offline step.
6. Do not approve the full four-part layout from a high cache-hit percentage. A proposed contiguous-range cache must re-measure byte-accounted retained buffers, FST retention, eviction and copying with the same logs; its benefit is not included in this verdict.

## Source anchors and reproduction

- [Directory hook](/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5/crates/core/src/dir.rs:94)
- [Store read-only injection and tail prefetch](/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5/crates/core/src/store.rs:3812)
- [Benchmark Q1–Q8 implementation](/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5/bench/magpie/src/main.rs:630)
- [Lazy field-reader cache](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/index/segment_reader.rs:229)
- [Whole FST read](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/termdict/fst_termdict/termdict.rs:92)
- [TermInfo retained bytes](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/termdict/fst_termdict/term_info_store.rs:123)
- [Whole column range read](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-columnar-0.27.0/src/dynamic_column.rs:254)
- [Postings range read](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/index/inverted_index_reader.rs:205)
- [Positions range read](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/index/inverted_index_reader.rs:259)

Primary artifacts under `/tmp/magpie-disk-research/`:

- [stage2-envelope-manifest.json](/tmp/magpie-disk-research/stage2-envelope-manifest.json) — complete file lengths, framing, raw/zstd counts and equality hashes.
- [stage2-source-before.json](/tmp/magpie-disk-research/stage2-source-before.json) — source file inventory and schema-12 payloads.
- [stage2-source-after.json](/tmp/magpie-disk-research/stage2-source-after.json) — identical post-probe inventory.
- [stage2-provenance.json](/tmp/magpie-disk-research/stage2-provenance.json) — source/input/compiler hashes.
- [stage2-summary-small.csv](/tmp/magpie-disk-research/stage2-summary-small.csv) — every small query/configuration/trace row.
- [stage2-summary-real-wildchat.csv](/tmp/magpie-disk-research/stage2-summary-real-wildchat.csv) — every real-wildchat query/configuration/trace row.
- [stage2-exact-times.json](/tmp/magpie-disk-research/stage2-exact-times.json) — five exact decode and decode+CRC replay timings per distinct job.
- [stage2-exact-map.json](/tmp/magpie-disk-research/stage2-exact-map.json) — phase/configuration to exact timing job.
- [stage2-exact-jobs.json](/tmp/magpie-disk-research/stage2-exact-jobs.json) — exact frames/multiplicities measured.
- [stage2-costs-small.json](/tmp/magpie-disk-research/stage2-costs-small.json) — per-block decode/CRC and copy-size samples.
- [stage2-costs-real-wildchat.json](/tmp/magpie-disk-research/stage2-costs-real-wildchat.json) — same for real-wildchat.
- [stage2-lru-check.json](/tmp/magpie-disk-research/stage2-lru-check.json) — literal-vs-optimized LRU validation.
- [stage2-audit.json](/tmp/magpie-disk-research/stage2-audit.json) — all envelope hashes, source/data immutability and privacy checks.
- [probe/src/main.rs](/tmp/magpie-disk-research/probe/src/main.rs) — read-only Directory and truth-checked queries.
- [probe/src/bin/decode.rs](/tmp/magpie-disk-research/probe/src/bin/decode.rs) — exact miss-block replay.
- [probe/src/bin/cost.rs](/tmp/magpie-disk-research/probe/src/bin/cost.rs) — per-block and assembly measurements.
- [stage2_envelope.py](/tmp/magpie-disk-research/stage2_envelope.py) — complete encoder/decoder and equality/corruption checks.
- [stage2_model.py](/tmp/magpie-disk-research/stage2_model.py) — ordered byte-cache model.
- [stage2_compact.py](/tmp/magpie-disk-research/stage2_compact.py) — lossless range-log compaction.

```sh
# Existing replacement fixtures; all outputs remain in the scratch directory.
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
export CARGO_TARGET_DIR=/tmp/magpie-disk-research/target
export CARGO_NET_OFFLINE=true
nice -n 15 cargo build --offline --release -j 2 --manifest-path /tmp/magpie-disk-research/probe/Cargo.toml
nice -n 15 python3 /tmp/magpie-disk-research/stage2_envelope.py
# Trace each dataset sequentially with target/release/disk-envelope-probe:
# <scratch>/stores/<dataset> <repo>/data/<dataset> <scratch>/traces/<dataset>
# Then stage2_compact.py <dataset>, stage2_model.py <dataset>.
# cost <cost-spec-dataset.json> <costs-dataset.json>; stage2_jobs.py;
# decode <stage2-exact-jobs.json> <stage2-exact-times.json>;
# stage2_summarize.py <dataset>; stage2_write_report.py.
# Run timing probes sequentially; these are direction-only on the busy machine.
```

## Appendix: the original snapshots, before their folders disappeared

| Dataset | Block / level | .idx envelope | .pos envelope | .term envelope | .fast envelope | Total saved |
| --- | --- | --- | --- | --- | --- | --- |
| small | 16 KiB / 1 | 137,134,352 | 71,771,644 | 27,153,579 | 31,327,309 | 60,802,270 |
| small | 16 KiB / 3 | 138,166,973 | 70,898,796 | 26,862,898 | 30,743,160 | 61,517,327 |
| small | 64 KiB / 1 | 135,655,123 | 71,623,563 | 27,092,081 | 31,218,083 | 62,600,304 |
| small | 64 KiB / 3 | 136,175,870 | 71,230,101 | 26,320,954 | 30,994,603 | 63,467,626 |
| real-wildchat | 16 KiB / 1 | 92,580,845 | 120,364,715 | 46,596,882 | 22,723,391 | 66,241,666 |
| real-wildchat | 16 KiB / 3 | 93,082,301 | 119,916,610 | 46,218,403 | 22,619,393 | 66,670,792 |
| real-wildchat | 64 KiB / 1 | 91,744,652 | 120,471,745 | 46,567,379 | 22,864,497 | 66,859,226 |
| real-wildchat | 64 KiB / 3 | 91,674,056 | 120,076,140 | 45,481,711 | 22,705,736 | 68,569,856 |

Those original envelope files and full equality hashes remain under `original-envelopes/` and `original-stage2-envelope-manifest.json`; source hashes are in `original-stage2-source-before.json`. Original all-folder lengths were 514,409,381 / 578,927,626 bytes. Original selected-layout 16 KiB/level-1 savings were 46,381,867 / 48,135,914 bytes. These are byte results only; the completed query evidence belongs to the replacement snapshots above.
