# Magpie APFS allocation investigation

2026-12-04. Requested revision and captured build source: `5feeb1e04a988484ce6503715573cd25fadb9f6b`; Tantivy 0.27.0. By the build capture, the shared checkout had advanced externally to docs/results-only commit `a71b6ca8aa46fa77babc13406220d2d9ecaa7729`; every captured core/bench source, Cargo.lock and fair-disk source hash was verified identical to requested `5feeb1e`. It later advanced externally to `e0574f36d28b1c69d8662c3f9e507e0bcd2e0285` (schema 13). All experiment cores remain the captured schema-12 source, with only the explicit scratch prototype patch. No repository file was edited or committed by this task. All generated files and stores were confined to `/tmp/magpie-disk-alloc/`. macOS 26.5.2, Darwin 25.5.0, arm64, APFS, 4096-byte filesystem blocks. Busy shared laptop; processes at `nice -n 15` or lower priority, at most four compilation jobs/codegen units per invocation. No timing claims.

**Finding: the excess is reclaimable APFS allocation in live immutable segment files. It is not WAL reservation, stale generations, previews in separate files, or ordinary per-file rounding.** Ordinary `cp -R` gives byte-identical stores with allocation equal to their file lengths rounded per file. Closing, reopening, waiting and later commits did not repair the original allocation in the controlled experiments. Merely truncating to the existing length also does not repair it. A scratch prototype that extends a completed segment by one byte, truncates back, then performs the existing fsync before publication removes nearly all allocation overhead on fresh loads.

## 1. Comparable headline measurements

W/A/L below come from the actual `bench/fair-disk.mjs rest` implementation, contract `fair-disk-4`, after loader exit 0. W includes every regular file; A is one `du -sk`; L is `CommitPoint::files` from both stopped manifests, excluding metadata/WAL as the contract specifies. Each per-file inventory runs `stat -f '%z %b'`, cross-checks Python `st_size/st_blocks`, and reconciles `sum(st_blocks × 512)` plus directories with `du`. Closed-state inventories additionally hash every file; the before-close diagnostic omits content hashing. All headline walks are complete. The normal loaders use pieces on, zstd9/1 MiB span docstores, one indexing thread, 64 MiB input commit steps and normal merge policy, no forced final merge, default bench durability `None` (temporary spool).

| Fresh main store | W | A | L | A − W | Ordinary 4 KiB rounding |
| --- | --- | --- | --- | --- | --- |
| small | 514,416,088 | 552,656,896 | 514,358,459 | 38,240,808 | 102,952 |
| real-wildchat | 578,914,710 | 613,695,488 | 578,854,224 | 34,780,778 | 214,634 |

Sources: [small inventory](small-at-rest.json), [small fair snapshot](small.ingest.json), [real inventory](real-wildchat-at-rest.json), [real fair snapshot](real-wildchat.ingest.json), [environment and input hashes](environment.json), [loader exit records](loads.json). Initial load counts were 809,982 and 454,445; the loader verified the stored counts. The two data-file SHA256 values equal the stage-4 input hashes. The earlier stage-4 fresh stores were W 514,412,247 / 578,951,388 and A 552,792,064 / 613,429,248. Fresh byte layouts differ slightly; these are separately identified samples, not edits to the old measurements.

The Quickwit numbers here are **previous-run evidence**, not rerun in this task: small A 487,120,896, real-wildchat A 504,152,064. [Preserved reference and source SHA](stage4-reference.json), original `/tmp/magpie-disk-stage4/summary.json`. No Docker was needed.

| A gap versus saved Quickwit | Fresh main − Quickwit | Fully reclaimed main − Quickwit |
| --- | --- | --- |
| small | 65,536,000 | 27,398,144 |
| real-wildchat | 109,543,424 | 74,977,280 |

Even removing the allocation slack does not make the unchanged format smaller than Quickwit on A. Neither W nor L shrinks when allocation alone is reclaimed.

## 2. Every file kind, after clean shutdown

### small

| Kind | Files | File length W | Allocated A | A − W |
| --- | --- | --- | --- | --- |
| locks | 5 | 0 | 0 | 0 |
| spans/.managed.json | 1 | 746 | 4,096 | 3,350 |
| spans/live/.fast | 3 | 30,449,419 | 32,047,104 | 1,597,685 |
| spans/live/.fieldnorm | 3 | 297 | 12,288 | 11,991 |
| spans/live/.idx | 3 | 177,431,645 | 189,820,928 | 12,389,283 |
| spans/live/.pos | 3 | 76,405,035 | 93,556,736 | 17,151,701 |
| spans/live/.store | 3 | 166,013,350 | 167,698,432 | 1,685,082 |
| spans/live/.term | 3 | 29,382,686 | 31,469,568 | 2,086,882 |
| spans/meta.json (includes commit payload) | 1 | 27,941 | 28,672 | 731 |
| spool | 1 | 0 | 0 | 0 |
| store.json | 1 | 37 | 4,096 | 4,059 |
| traces/.managed.json | 1 | 838 | 4,096 | 3,258 |
| traces/live/.del | 2 | 12,050 | 16,384 | 4,334 |
| traces/live/.fast | 3 | 4,931,758 | 6,197,248 | 1,265,490 |
| traces/live/.fieldnorm | 3 | 297 | 12,288 | 11,991 |
| traces/live/.idx | 3 | 1,450,167 | 1,564,672 | 114,505 |
| traces/live/.pos | 3 | 891 | 12,288 | 11,397 |
| traces/live/.store | 3 | 20,144,052 | 21,114,880 | 970,828 |
| traces/live/.term | 3 | 8,136,812 | 9,064,448 | 927,636 |
| traces/meta.json (includes commit payload) | 1 | 28,067 | 28,672 | 605 |
| wal | 0 | 0 | 0 | 0 |
| temporary | 0 | 0 | 0 | 0 |
| unpublished/old-generation segment files | 0 | 0 | 0 | 0 |
| Directories | 4 | not part of W | 0 | 0 |
| All regular files | 49 | 514,416,088 | 552,656,896 | 38,240,808 |

Largest contributors:

| File | Length | Allocated | Excess |
| --- | --- | --- | --- |
| e3fc46fe18a24d109b508036bed8cdb3.pos | 67,730,162 | 84,090,880 | 16,360,718 |
| e3fc46fe18a24d109b508036bed8cdb3.idx | 156,241,897 | 167,784,448 | 11,542,551 |
| 35119976761d4e9ea924bbbe96db4cab.store | 7,160,868 | 8,187,904 | 1,027,036 |
| 35119976761d4e9ea924bbbe96db4cab.term | 3,201,530 | 4,198,400 | 996,870 |
| traces/999fb4ad59c74e5a8e5ba821e7468f6c.fast | 2,269,473 | 3,096,576 | 827,103 |

### real-wildchat

| Kind | Files | File length W | Allocated A | A − W |
| --- | --- | --- | --- | --- |
| locks | 5 | 0 | 0 | 0 |
| spans/.managed.json | 1 | 1,722 | 4,096 | 2,374 |
| spans/live/.fast | 7 | 18,259,872 | 22,233,088 | 3,973,216 |
| spans/live/.fieldnorm | 7 | 693 | 28,672 | 27,979 |
| spans/live/.idx | 7 | 126,552,894 | 138,473,472 | 11,920,578 |
| spans/live/.pos | 7 | 133,157,386 | 139,575,296 | 6,417,910 |
| spans/live/.store | 7 | 196,215,054 | 200,007,680 | 3,792,626 |
| spans/live/.term | 7 | 51,766,605 | 56,537,088 | 4,770,483 |
| spans/meta.json (includes commit payload) | 1 | 28,415 | 28,672 | 257 |
| spool | 1 | 0 | 0 | 0 |
| store.json | 1 | 37 | 4,096 | 4,059 |
| traces/.managed.json | 1 | 1,707 | 4,096 | 2,389 |
| traces/live/.del | 5 | 15,617 | 28,672 | 13,055 |
| traces/live/.fast | 6 | 6,547,803 | 7,335,936 | 788,133 |
| traces/live/.fieldnorm | 6 | 594 | 24,576 | 23,982 |
| traces/live/.idx | 6 | 1,370,115 | 1,556,480 | 186,365 |
| traces/live/.pos | 6 | 1,386 | 24,576 | 23,190 |
| traces/live/.store | 6 | 34,116,467 | 36,196,352 | 2,079,885 |
| traces/live/.term | 6 | 10,849,738 | 11,603,968 | 754,230 |
| traces/meta.json (includes commit payload) | 1 | 28,605 | 28,672 | 67 |
| wal | 0 | 0 | 0 | 0 |
| temporary | 0 | 0 | 0 | 0 |
| unpublished/old-generation segment files | 0 | 0 | 0 | 0 |
| Directories | 4 | not part of W | 0 | 0 |
| All regular files | 94 | 578,914,710 | 613,695,488 | 34,780,778 |

Largest contributors:

| File | Length | Allocated | Excess |
| --- | --- | --- | --- |
| 0b4e94349bb84509b44485d824d51847.idx | 76,119,364 | 83,898,368 | 7,779,004 |
| 0b4e94349bb84509b44485d824d51847.pos | 81,647,695 | 83,972,096 | 2,324,401 |
| traces/92ef7b7d3a634470a56669775ad695c9.store | 2,724,087 | 3,772,416 | 1,048,329 |
| ef7289417d8d4e358ab58a5f5a43696f.term | 5,265,711 | 6,295,552 | 1,029,841 |
| c47584645abc4e6ca29bf10100b91f59.idx | 2,179,792 | 3,153,920 | 974,128 |

F73 (`docs/FINDINGS.md:4908` at the requested revision) observed the same allocation category but left later reclamation unmeasured. This report supplies the lifecycle and copy experiments; it does not transfer one old snapshot’s saving to another.

All segment files in these closed stores belong to the published live set. `.managed.json` is a small GC registry; it is not evidence of hidden additional files. The empty spool file is the only log-like regular file at rest; `wal/` is empty. No temp or old-generation segment file contributes to the excess. Directories and lock files account for zero allocated bytes in these samples.

**Embedded data is not counted twice:** commit payloads are JSON strings inside each `meta.json`; the traces index also holds its commit-record document. Previews are stored fields within `.store` files, not separate preview files. Physical allocation cannot be apportioned to an embedded preview or commit document by `stat`; their separate allocated contribution is **not measured**. See [crates/core/src/store.rs:3043](/tmp/magpie-disk-alloc/core-src/store.rs:3043), [crates/core/src/span.rs:420](/tmp/magpie-disk-alloc/core-src/span.rs:420), [crates/core/src/span.rs:455](/tmp/magpie-disk-alloc/core-src/span.rs:455), [crates/core/src/span.rs:1055](/tmp/magpie-disk-alloc/core-src/span.rs:1055).

## 3. Lifecycle: close, waiting, reopen and later commits

### small-repeat

| Point | W | A | L |
| --- | --- | --- | --- |
| before-close | not stable | not stable | not stable |
| after-close | 514,412,204 | 551,788,544 | 514,354,575 |
| at-rest | 514,412,204 | 551,788,544 | 514,354,575 |
| passive | 514,412,204 | 551,788,544 | 514,354,575 |
| read-reopen-open | 514,412,204 | 551,788,544 | 514,354,575 |
| read-reopen | 514,412,204 | 551,788,544 | 514,354,575 |
| writer-reopen-open | 514,412,204 | 551,788,544 | 514,354,575 |
| writer-reopen | 514,412,204 | 551,788,544 | 514,354,575 |
| later-empty-commit-open | 514,412,204 | 551,788,544 | 514,354,575 |
| later-empty-commit | 514,412,204 | 551,788,544 | 514,354,575 |

Passive observation was 191.3 seconds after the first at-rest inventory. This interval describes the reclamation observation, not performance. Open-state inventories are diagnostic `stat` walks, not fair at-rest headlines. Closed-state follow-ups also have `*.fair.json` records made by `fair-disk.mjs rest`.

| A real later commit | W | A | L |
| --- | --- | --- | --- |
| before | 514,412,204 | 551,788,544 | 514,354,575 |
| after one synthetic new span + commit + close | 514,425,227 | 551,841,792 | 514,366,772 |

### real-wildchat

| Point | W | A | L |
| --- | --- | --- | --- |
| before-close | 578,914,710 | 613,695,488 | 578,854,224 |
| after-close | 578,914,710 | 613,695,488 | 578,854,224 |
| at-rest | 578,914,710 | 613,695,488 | 578,854,224 |
| passive | 578,914,710 | 613,695,488 | 578,854,224 |
| read-reopen-open | 578,914,710 | 613,695,488 | 578,854,224 |
| read-reopen | 578,914,710 | 613,695,488 | 578,854,224 |
| writer-reopen-open | 578,914,710 | 613,695,488 | 578,854,224 |
| writer-reopen | 578,914,710 | 613,695,488 | 578,854,224 |
| later-empty-commit-open | 578,914,710 | 613,695,488 | 578,854,224 |
| later-empty-commit | 578,914,710 | 613,695,488 | 578,854,224 |

Passive observation was 98.0 seconds after the first at-rest inventory. This interval describes the reclamation observation, not performance. Open-state inventories are diagnostic `stat` walks, not fair at-rest headlines. Closed-state follow-ups also have `*.fair.json` records made by `fair-disk.mjs rest`.

| A real later commit | W | A | L |
| --- | --- | --- | --- |
| before | 578,914,710 | 613,695,488 | 578,854,224 |
| after one synthetic new span + commit + close | 578,927,085 | 613,752,832 | 578,865,773 |

The later-write experiment used an isolated branch of each store: only immutable live segment files were hard-linked to preserve their original allocation; metadata, locks and spool were independent files. The branch started with exactly the source W/A/L. Each appended one synthetic span, verified a count increment of one, and closed. The source content hashes were checked unchanged afterwards. Both roots are measured separately, never summed as physical volume usage. This tests a real later commit while retaining the original bytes for the other experiments.

The first small run performed copying before reopen, and its source A dropped during that combined interval. That sequence cannot isolate a reopen effect. It is retained in `small-*.json` and explicitly superseded for the reopen question by `small-repeat`, which performs reopen/commit before any copying. The controlled real-chat sequence similarly measures the original before copies. One initial small load failed when a before-close measurement raced a merge; no headline is taken from it, and its owned store was deleted. The retry records an unstable before-close sample rather than stopping the loader. See [failed attempt](attempt1-loads.json) and `*-before-close.json`.

## 4. Copies have different A, despite identical bytes

| Source | Method | Copy W | Copy A | Copy L | Source A immediately after |
| --- | --- | --- | --- | --- | --- |
| small | cp | 514,416,088 | 514,519,040 | 514,358,459 | not isolated |
| small | clone | 514,416,088 | 514,519,040 | 514,358,459 | not isolated |
| small | stream64 | 514,416,088 | 528,674,816 | 514,358,459 | not isolated |
| small-repeat | cp | 514,412,204 | 514,519,040 | 514,354,575 | 551,788,544 |
| small-repeat | clone | 514,412,204 | 514,519,040 | 514,354,575 | 544,124,928 |
| small-repeat | stream64 | 514,412,204 | 529,743,872 | 514,354,575 | 544,124,928 |
| real-wildchat | cp | 578,914,710 | 579,129,344 | 578,854,224 | 613,695,488 |
| real-wildchat | clone | 578,914,710 | 579,137,536 | 578,854,224 | 588,824,576 |
| real-wildchat | stream64 | 578,914,710 | 579,129,344 | 578,854,224 | 588,824,576 |

`cp` means `/bin/cp -R`; `clone` means `/bin/cp -cR`; `stream64` explicitly reads and writes 65,536-byte chunks and fsyncs the destination. Every regular file in each copy has exactly the source length and SHA256. Copy stores were removed immediately after verification. APFS clones are shared extents, so `du` is the contract metric here, not uniquely owned physical volume space. Cloning also reduced the **source** allocation in the isolated experiments without changing its length or content hash. This explains why looking only at saved copies can miss the fresh-store excess. The 64 KiB stream has a large residual on the first small sample; larger write chunks alone are not a demonstrated universal fix.

The observed source change on cloning is also independently reproduced with synthetic bytes: [copy-probe2.json](copy-probe2.json). It is an APFS side effect measured here; no specific private kernel reclamation algorithm is claimed.

## 5. Cause, and the code path

The demonstrated cause is **allocation slack created by ordinary growing file writes on this APFS system**. This is stronger than guessing from the engine inventory: standalone `open`/`write`/`fsync`/`close` probes, with no Magpie, Tantivy, mmap or preallocation call, reproduce the excess. A real shrink (grow by one byte, shrink back) releases it while preserving the exact logical contents. Ordinary per-file rounding remains. The precise APFS allocation heuristic and whether its internal implementation calls this speculative allocation, retained tail extents or another mechanism are **not established**; APFS internals were not traced.

| Synthetic file length | write() chunk | A after close | A after same-length truncate | A after grow/shrink |
| --- | --- | --- | --- | --- |
| 67,730,162 | 8,192 | 84,172,800 | 84,172,800 | 67,731,456 |
| 67,730,162 | 65,536 | 67,731,456 | 67,731,456 | 67,731,456 |
| 67,730,162 | 1,048,576 | 67,731,456 | 67,731,456 | 67,731,456 |
| 156,241,897 | 8,192 | 168,599,552 | 168,599,552 | 156,241,920 |
| 156,241,897 | 65,536 | 156,241,920 | 156,241,920 | 156,241,920 |
| 156,241,897 | 1,048,576 | 156,241,920 | 156,241,920 | 156,241,920 |

[large_write_probe.py](large_write_probe.py), [raw measurements](large-write-probe.json). Smaller fixed-size probes separately test `fsync`, `F_FULLFSYNC`, close, reopen, same-size truncate, grow/shrink, and shrink/restore: [apfs-probe.json](apfs-probe.json), [apfs-matrix.json](apfs-matrix.json). The small-write allocation amount varied between trials, so neither chunk size nor one fresh A is a filesystem guarantee.

Source inspection identifies the application boundary. Repo file:line references below refer to requested revision `5feeb1e`; exact stable copies are retained in `core-src/` and `bench-src/`. The live checkout has since advanced, so its line numbers/content may differ:

- [crates/core/src/dir.rs:108](/tmp/magpie-disk-alloc/core-src/dir.rs:108): `IndexDir::open_write` creates a new file and wraps it in `BufWriter::new`. [crates/core/src/dir.rs:74](/tmp/magpie-disk-alloc/core-src/dir.rs:74): `FileWriter::write` delegates to `File::write`; termination flushes and calls plain `fsync` on macOS ([crates/core/src/dir.rs:59](/tmp/magpie-disk-alloc/core-src/dir.rs:59)). This path neither preallocates nor changes the file length explicitly.
- [src/directory/footer.rs:157](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/directory/footer.rs:157): Tantivy appends its checksum footer, then terminates the underlying writer. `tantivy-common-0.27.0/src/writer.rs:85` flushes the outer `BufWriter` before invoking inner termination. That is the safe point considered for the scratch prototype.
- [src/directory/mmap_directory/mod.rs:39](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/directory/mmap_directory/mod.rs:39): mmap opens a file for reading and calls `Mmap::map`. It is not a growing writable mapping. Tantivy’s own `SafeFileWriter` also uses normal `File::write`/`sync_data` at lines 323–350; Magpie overrides the writer through `IndexDir`.
- [crates/core/src/wal.rs:351](/tmp/magpie-disk-alloc/core-src/wal.rs:351), [crates/core/src/wal.rs:610](/tmp/magpie-disk-alloc/core-src/wal.rs:610), [crates/core/src/wal.rs:654](/tmp/magpie-disk-alloc/core-src/wal.rs:654): log/spool files are created/truncated, appended in blocks, then rotated and unlinked after their records are committed. No `fallocate`, `F_PREALLOCATE`, or reserved-size `set_len` is present on the inspected production paths. The measured empty spool/WAL makes them irrelevant to this at-rest excess; retained live WAL allocation is a different, unmeasured workload.
- [crates/core/src/store.rs:4084](/tmp/magpie-disk-alloc/core-src/store.rs:4084): close waits for the writer/merges. [crates/core/src/store.rs:2893](/tmp/magpie-disk-alloc/core-src/store.rs:2893): writer reopen removes unpublished unfinished segment files. [src/directory/managed_directory.rs:125](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/directory/managed_directory.rs:125): Tantivy GC finds files outside the live set under `META_LOCK`, then deletes whole files. It does not trim slack from live files. [src/indexer/segment_updater.rs:476](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/indexer/segment_updater.rs:476) and line 697 call GC after commits/merges. This explains why extra GC cannot reclaim the measured excess: it is inside live files.
- [src/indexer/segment_updater.rs:39](/Users/anuragojha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tantivy-0.27.0/src/indexer/segment_updater.rs:39): sync the directory, then atomically write `meta.json`; [crates/core/src/dir.rs:123](/tmp/magpie-disk-alloc/core-src/dir.rs:123): Magpie flushes metadata before rename and syncs the directory afterwards. Keep this durability ordering. `CommitPoint::files` documents that published segment files are immutable ([crates/core/src/store.rs:3055](/tmp/magpie-disk-alloc/core-src/store.rs:3055)).

Apple documents `ftruncate` as changing logical length, losing bytes only beyond the new length; it does not promise that a same-length call will deallocate slack. [Apple truncate(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/truncate.2.html), read 2026-12-04. Apple documents explicit preallocation separately as `F_PREALLOCATE`; the production paths above do not call it. [Apple fcntl(2)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html), read 2026-12-04. These docs support API semantics, not a claim to know the APFS allocator internals.

## 6. Fix experiments, savings, and risks

| Dataset | Initial A | Fully reclaimed A | Total initial → final reduction | Same-length truncate marginal saving | Grow/shrink marginal saving after copies |
| --- | --- | --- | --- | --- | --- |
| small | 552,656,896 | 514,519,040 | 38,137,856 | 0 | 28,024,832 |
| real-wildchat | 613,695,488 | 579,129,344 | 34,566,144 | 0 | 9,695,232 |

The initial-to-final reduction includes the separately measured clone side effect; it is **not** mislabeled as the marginal result of the later truncate call. Ordinary `cp -R` independently recovers the entire initial-to-rounded-file difference. For in-place trim, every file length and SHA256 before/after the trim is identical. Both trimmed stores reopened with their original counts and passed Q1–Q8 once, including the strong full-value Q4 check. [small trim](small-trim.json), [real trim](real-wildchat-trim.json), [small correctness](small-trimmed-queries.json), [real correctness](real-wildchat-trimmed-queries.json).

### Integrated pre-publication prototype

The scratch copy of `dir.rs` adds `metadata().len()`, a checked `set_len(len + 1)`, and `set_len(len)` immediately before the original `to_disk` call in `FileWriter::terminate_ref`. Everything else in core is unchanged. No repo patch was applied. [Exact diff](trim-dir.diff), [build script](build_trim.py), [build provenance](trim-build.json), [loader runs](prototype-loads.json).

| Fresh prototype store | W | A | L | A − W | A reduction versus fresh main |
| --- | --- | --- | --- | --- | --- |
| small | 514,415,095 | 514,510,848 | 514,357,466 | 95,753 | 38,146,048 |
| real-wildchat | 578,911,965 | 579,121,152 | 578,851,479 | 209,187 | 34,574,336 |

The prototype uses fresh full bench loads for both datasets and the original main-core query checker. Both pass Q1–Q8 once. The fresh rebuilds were not byte-identical; small W/layout differences are retained rather than attributed to allocation. The reason for these small W differences was not investigated. The byte-identical offline trim is the controlled proof that allocation alone can be reclaimed. The prototype measures the complete implementation mechanism on new loads, including normal commits and merges. It does **not** prove production crash safety.

Fix choices:

1. **Release slack when an immutable file is finalized, before publication.** The prototype above directly measures this. Preserve the final footer, flush the buffer first, check overflow, propagate both length-change errors, retain the existing file/directory durability sequence, and never publish a file if the restoring shrink fails. It adds metadata lookup and two file-length syscalls per segment component; speed and fsync cost are **not measured**. A crash in the temporary one-byte-long state should leave an unpublished file for normal recovery to discard, but that is a source-ordering argument, not a power-loss test. Fault injection and crash/reopen/merge checks are needed before product use.
2. **Rewrite/copy a closed store into a new directory.** `cp -R` measured the full recovery above, with every file hash equal. Operational adoption needs an exclusive writer boundary, a fully durable new tree, verification and an atomic cutover/recovery plan. It needs temporary disk headroom and rewrites data; speed and interrupted-copy recovery are not measured. Clones share extents and have the source-allocation side effect shown above; their `du` is not a unique-space billing measurement.
3. **Larger buffering.** Synthetic 64 KiB/1 MiB writes can avoid the excess, but the first small 64 KiB streaming copy still retained substantial slack. A 64 KiB writer variant was compiled in scratch; no full-store run of it is claimed. Do not treat it as an established fix. It adds writer buffering and changes write shape; write speed, memory cost under concurrent segments and robust byte recovery need measurement.
4. **Same-size truncate at close, WAL trimming, extra GC, or waiting.** Same-size truncate measured zero saving; WAL/empty spool contributes zero here; no dead segment files were present. Waiting/reopen/no-op and real later commits did not cure the controlled originals. No supported saving can be assigned to these proposals.

Do **not** grow/shrink already published segment files as a production maintenance routine. Readers/mmap, backups and recovery expect their exact immutable length; a crash between calls can leave a published footer followed by an extra byte. The offline mutation here was only a scratch experiment. Shrinking a real data byte and restoring it would be still worse: it creates a data-loss interval, and was used only on synthetic throwaway bytes.

## 7. What is not measured

- Kernel allocation internals, syscall tracing, other APFS versions/devices, Linux/Windows/filesystems, volume-level exclusive space, snapshots, and unlinked-but-open files beyond the fair folder boundary.
- Reclamation over hours, unmount/reboot, or disk pressure. Passive intervals above are the entire waiting evidence.
- WAL-heavy `Durability::Os`/`Disk` ingest, recovery with nonempty accepted-write logs, and production tenant concurrency.
- Power loss and injected failures between the two `set_len` calls or before/after fsync/publication; interrupted migration, S3, export/backup concurrency, deletion/purge and old-reader behavior of the prototype.
- Write/query speed, CPU regression, memory admission and throughput. Incidental loader timer fields are not performance results.
- Full exhaustive answer parity: Q1–Q8 and counted loads were checked; no exhaustive full-dataset export equality was run. Offline per-file equality is stronger for the allocation-only mutation of those exact source files.

## 8. Reproduction and audit

[reproduce.md](reproduce.md) gives the commands. [build-provenance.json](build-provenance.json) hashes every core/bench source and the already-built dependency rlibs used by direct `rustc`; current core is freshly compiled, not reused from the prior modified experiment. No Cargo resolution, dependency upgrade or repo build output occurred. Snapshot `rows` preserve every `stat -f` result, lengths, allocation, inode, mtime, live membership and hashes, including all copied/trimmed variants. [summary.json](summary.json) derives the arithmetic; [audit.json](audit.json) verifies captured source against `git show 5feeb1e:<path>`, records the external checkout change, and verifies checks and cleanup. All created large stores/copies/branches and synthetic data files were removed. Scripts, source copies, binaries and hash/count/size evidence remain; no real data text or needle is saved in the results.
