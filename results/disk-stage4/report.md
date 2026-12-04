# Magpie disk research, stage 4

2026-12-04. Repository read-only at `5feeb1e04a988484ce6503715573cd25fadb9f6b`; Tantivy remains `=0.27.0`. All experiment writes are under `/tmp/magpie-disk-stage4/`. Busy shared Mac, low priority, bytes and read counts only. No query-speed or ingest-speed result is claimed.

**Verdict: the byte target is reachable in a lossless component layout; the complete “same answers and no slower queries” goal is NOT PROVED.** The strongest measured layout is **416,531,887 bytes on small and 465,204,553 on real-wildchat**, counting even Magpie's existing metadata. These are sums of serialized, verified replacement components, **not final inventories of a running combined implementation**. They clear 95% of the real Quickwit published-file totals by **32,383,431 / 1,742,942 bytes**. Integration, lifecycle and quiet query comparisons remain necessary. This is a GO for building the candidate, not permission to claim the full goal achieved.

There are two distinct disk comparisons. The fair harness reports whole-folder file lengths **W**, allocated bytes **A**, and published/live file lengths **L** separately. On **W alone, existing Magpie already exceeds the 5% goal on both datasets without any change**. The harder plan target concerns **L**. This report retains that target instead of using Quickwit's preallocated WALs to conceal a live-data loss. Nothing here proves relative query performance against Quickwit.

## 1. The real target, measured

The harness selects `quickwit/quickwit:v0.9.3` in `bench/quickwit/run.sh:10`; `bench/lanes/latest.env` supplies no different Quickwit image. After the user's explicit download authorization, the downloaded and executed reference was:

```
quickwit/quickwit@sha256:7c3f5061ea7c00921205c295833f152871d057ec1a9e4c9b1d36131dacc420bd
```

Platform `linux/arm64`; image ID has the same SHA. The runtime version API reports v0.9.3, build commit `15e3429ec22454c6fb2ad2090d14033689c45490`. Evidence: [image](quickwit/image.json), [small](quickwit/small.json), [real-wildchat](quickwit/real-wildchat.json), [container ledger](quickwit/runtime.json), [runner](quickwit.py), [disk plan](qw-state.mjs). The initial [availability check](quickwit-availability.json) predates download approval and is superseded by these measurements.

Used the checked-in `bench/quickwit/index.yaml` and `node.yaml`, their SHA256 values recorded in each result. Local ingest completed and its document count matched truth: **809,982 / 454,445**. A `*` search with no returned hits independently counted the same documents. Both intermediate-result cache capacities were read back as zero. Each dataset has one Published split; stopped metastore file lengths equal the pre-stop describe cross-check.

The runner invokes the **actual `bench/fair-disk.mjs rest`**, contract `fair-disk-4`, which stops the query server, verifies clean exit, then performs the stable double walk, `du`, and Published split resolution. Both snapshots are complete, stable on the first walk attempt, with server exit 0 and no OOM. Roots include all of Quickwit's `data_dir`, including WALs and queues. Input, image and stdout logs are outside the store boundary, as in the harness.

| Bytes at rest | small | real-wildchat |
| --- | ---: | ---: |
| Quickwit W: all regular file lengths | 741,000,989 | 759,982,226 |
| Quickwit A: allocated bytes, `du -sk` | 487,120,896 | 504,152,064 |
| Quickwit L: Published split file lengths, exact | **472,542,441** | **491,523,679** |
| Strict 5% L target: floor(L × 95 / 100) | **448,915,318** | **466,947,495** |
| 5% W target: floor(W × 95 / 100) | 703,950,939 | 721,983,114 |
| Prior plan's emulation reference, superseded | 470,745,646 | 490,762,969 |
| Magpie inherited source W | 514,404,102 | 578,921,381 |
| Magpie inherited source L | 514,346,473 | 578,860,895 |

Sources: [summary.json](summary.json), [source.json](source.json), [baseline-live.json](baseline-live.json), the two Quickwit results. Magpie L is the exact list from `CommitPoint::files`, obtained with [live.rs](live.rs); W is the SHA-inventoried source folder. Fresh controls rebuilt from current main were also measured through `fair-disk.mjs`: W **514,412,247 / 578,951,388**, L **514,354,618 / 578,890,902**. Their small layout differences are not mixed into the inherited-snapshot component calculations.

Quickwit's `queues/wal-00000000000000000000` and `wal/wal-00000000000000000000` are each **134,217,728 bytes** on both datasets. Their **268,435,456 bytes** count in W, even though sparse allocation makes A smaller. Baseline Magpie W is **30.5798% / 23.8244%** smaller than Quickwit W. This does not imply a corresponding allocated-byte win: fresh baseline Magpie A is **552,792,064 / 613,429,248**, above Quickwit A. Candidate A is **not measured**.

Limits: this is a disk-only run with **1 CPU**, 6 GiB container memory, swap limit equal to memory, and `nice -n 15` inside each container. The harness's normal server lane defaults to 8 CPUs; this run deliberately reduced CPUs for the shared laptop. It is not a complete fair timing run. Small's first search readiness attempt returned HTTP 500 after successful ingestion. The retry used that store; loader exit/count had passed, but the first loader's Docker OOM/exit-state fields were not retained and are marked null. The final server shutdown and disk snapshot are recorded. Full Quickwit query-answer parity was not run.

## 2. Baseline and overlap accounting

The component experiment starts from exact copies of the stage-2 stores. [prepare.py](prepare.py) verifies every source file SHA against `/tmp/magpie-disk-research/stage2-source-before.json`. Those stores and the inherited tracing binary were built at **cef1f2c428e80660c2678431b15a2b1ba5a4164a**, not current main. Current-main full rebuilds are separately labelled below. Source input hashes:

| Dataset | NDJSON bytes | SHA256 |
| --- | ---: | --- |
| small | 1,132,541,551 | `52685f776eded145a9ceef9c7269927b6b57158027bd4cecaa2f7a538abaf2d9` |
| real-wildchat | 899,301,207 | `42b092e6de04ba1cce1ee79a1c8e5841a79cdfa3f62ee7086a7df9ba9d020bb3` |

[layout.py](layout.py) parses Tantivy composites, verifies CRCs, proves an unchanged rebuild byte-identical, and removes only schema-13's indexed payloads for `parent_span_id`, `tr_root_span_id`, `tr_id`. It keeps their stored/column data. It then rebuilds composite directories and footers before recompression. This measures the proposed field-removal layout; **it does not create a valid schema-13 store or claim that the separate builder's implementation passed**.

Every envelope is physically serialized in memory with a 64-byte header, 24 bytes per 16 KiB block, a 96-byte footer, checksums, and raw fallback. Every distinct encoded envelope is decoded and compared with its input. Shared dictionaries and ID maps are serialized to scratch files. File lengths and hashes are retained in `*-files.json`; future product manifest/version/ownership overhead is **not measured**. Current metadata bytes remain counted unchanged in W.

| Baseline W arithmetic | small | real-wildchat |
| --- | ---: | ---: |
| Original source | 514,404,102 | 578,921,381 |
| Stage 2 `.idx` + `.pos`, 16 KiB/zstd 1 saving | −46,380,788 | −48,134,847 |
| Schema 13 additional saving, recompressed after Stage 2 | **−7,480,115** | **−9,824,535** |
| Baseline B used below | **460,543,199** | **520,961,999** |

Do not subtract the original raw schema-13 field estimates again: those overlap postings compression. Sources: inherited stage-2 report, [byte-model.json](byte-model.json), [byte-files.json](byte-files.json), [field-payloads.json](field-payloads.json). B's corresponding live bytes are **460,485,570 / 520,901,513**. Neither reaches the new L target.

## 3. Ranked changes, with measured marginal bytes

Ranked by real-wildchat saving. All rows are beyond B. To avoid double counting, each row explicitly gives its measurement context. The arithmetic sequence is **T → I → S → C → D**. Rows in this first table can be added **only with those contexts**. [analyze.py](analyze.py) derives every delta into [analysis.json](analysis.json).

| Rank / change | Additional bytes saved: small | real-wildchat | Context | Measured read work; risk / what breaks |
| --- | ---: | ---: | --- | --- |
| 1. D: rewrite docstores at zstd 19, same block targets | **9,827,217** | **18,449,429** | Disjoint `.store` files; after C | Q4 still 20 block reads; encoded bytes fall, decoded bytes almost unchanged. Valid pinned StoreReader reads every serialized doc identically. CPU/decode parity unmeasured; small's sampled decoded work increases slightly. |
| 2. T: compress `.term` + `.fast`, retain complete ranges/files | **12,605,346** | **15,611,854** | B → T, zstd 1 | 64 MiB range-cache replay eliminates repeat assembly on the recorded workload; whole-file decoded prototype passes 66 answer checks. Cold allocation, decoding and budget lifecycle remain risks. Block cache alone retains the known failure. |
| 3. I: exact span/trace ID lookup reusing string columns | **14,455,279** | **11,796,189** | T → T+I | Every original key/posting list verified. 144 / 320 sampled lookups per mode cause zero additional FileHandle reads after opening. SSTable CPU work remains; current product must route exact queries and manage new files, deletes and merges. |
| 4. S: union dictionary for `input`, `output`, `w_in`, `w_out` | **2,092,562** | **5,623,899** | T+I → T+I+S, zstd 1 | Every key/local ordinal verified; all 40 native FST rebuilds byte-identical. Direct lookup adds membership/rank work; native reconstruction has unmeasured cold build/memory cost. Current term reader cannot directly consume this new format. |
| 5. C: raise 16 KiB index/shared envelopes from zstd 1 to 19 | **5,030,908** | **4,276,075** | T+I+S → T+I+S+C | All encoded blocks round-trip. Block granularity stays 16 KiB; decoded logical size unchanged for the same payload. Codec CPU parity is not measured. |

Additional alternatives, **not additive to that table**:

| Change | small saving | real-wildchat saving | Limits |
| --- | ---: | ---: | --- |
| Compact IDs alone after B, without T | 20,460,266 | 16,702,534 | Includes removing original term/postings payloads and adding complete maps; overlaps T. |
| Shared input/output union with rank, alone after B | 1,049,060 | 3,655,077 | Full composite result; overlaps T, I/S contexts. With T its marginal is 795,887 / 2,494,780. |
| Adaptive plain/pointer full-store rebuild, after B | 11,974,330 | 1,782,188 | Separate current-main paired controls; cannot be added to inherited-store results or docstore/shared savings. |
| Same adaptive policy after B+T | 9,129,428 | **−1,365,807** | Real chat gets larger; reject as the real-chat gap closer in this measured family. |

Evidence: [byte-model.json](byte-model.json), [shared4-model.json](shared4-model.json), [shared4-strong-model.json](shared4-strong-model.json), [recompress.json](recompress.json), [adaptive-full-stores.json](adaptive-full-stores.json). Risks here mean unproved integration/performance; the lossless component checks did not detect a changed key, posting, position or serialized document.

## 4. Recovering term/fast bytes without repeated assembly

Two approaches were measured, with different evidence strength.

**Exact contiguous-range cache, replay model.** [ranges.py](ranges.py) replays the ordered stage-2 read-event streams, filtering **21,446,544 / 20,643,967** `.term`/`.fast` read calls. `.fast` complete ranges enter a byte-sized LRU; requested `.term` ranges remain retained for the reader lifetime. Model metadata charges 64 bytes per entry. It is an allowance, not an allocator measurement. Each query has a fresh reader, followed by repetitions; this is not a multiple-tenant resident set.

| Replay result | small | real-wildchat |
| --- | ---: | ---: |
| 64 MiB `.fast` cache: maximum counted payload + metadata, including retained term ranges | 24,422,312 | 35,256,087 |
| Repeat assembled bytes, 64 MiB | **0** | **0** |
| Repeat decoded bytes, 64 MiB | **0** | **0** |
| Repeat assembled bytes, 16 MiB | 13,142,875 | 0 |
| Q1 first execution assembled bytes, 64 MiB | 13,373,599 | 35,227,440 |
| Q1 first execution zstd-decoded bytes, 64 MiB | 7,560,850 | 35,741,600 |

Source: [range-cache.json](range-cache.json), [analysis.json](analysis.json). The cold work is still present; only repeat reconstruction disappears. This directly resolves the repeated contiguous-copy mechanism that made stage 3 NO-GO, without claiming a time saving.

**Whole-file decode prototype, actual queries.** [integrated.rs](integrated.rs) loads each original `.term`/`.fast` envelope once, validates block CRCs and the logical SHA, stores `OwnedBytes`, and serves read ranges as slices. `.idx`/`.pos` remain original in this correctness prototype. It uses the inherited core binary, not a finished stage-2/schema-13/ID/shared combination. It is a read-only immutable-fixture adapter with no watches and no writer locks.

| Prototype memory observation | small | real-wildchat |
| --- | ---: | ---: |
| Retained decoded Vec capacities | 72,900,160 | 87,425,245 |
| Largest counted peak: decoded capacities + current encoded capacity + allowances | 94,751,010 | 101,224,516 |
| Nominal experimental cap | 134,217,728 | 134,217,728 |

The count includes a 64 KiB scratch allowance and 256 bytes per file. **This is not a production memory bound**: the prototype reads the encoded file before its admission assertion; zstd internal allocations, container/allocator overhead and the rest of Magpie are not fully counted. It also excludes future shared-FST reconstruction and concurrent readers. A product implementation must reserve before allocating, meter decoder workspaces and retained views, bind ownership to segment/searcher lifetime, and handle eviction/admission failure.

Q1–Q8 ran three times on each dataset: **48 truth passes**. P1/C1/C2 contributed **18 additional baseline-equal answer hashes**, including phrase/contains behavior. All **66 hashes** equal the inherited original-store results; Q4 checks all result fields on the benchmark's 20 traces each repetition. [integrated-check.json](integrated-check.json), `integrated-{dataset}/answers.json` and `ranges.jsonl` contain hashes/counts/ranges only. No cold/warm latency delta, cache synchronization cost or live refresh behavior is measured.

## 5. Compact exact IDs while keeping Tantivy 0.27.0

Use the existing `StrColumn` dictionary to map the exact string to its ordinal. It is already SSTable-backed in pinned `tantivy-columnar-0.27.0/src/column/dictionary_encoded.rs`. Add ordinal → posting-list maps; no new string copy and no hash-only equality assumption. Unique keys use a bit-packed doc-ID permutation. Duplicate keys use packed offsets plus varint delta doc IDs. Each map includes a 40-byte header and 32-byte checksum. The probe compares every dictionary key and every decoded posting list against the original inverted index, including physical deleted documents; the product reader must still apply alive-doc filtering.

| Complete map bytes | small | real-wildchat |
| --- | ---: | ---: |
| `span_id` | 1,983,680 | 1,008,228 |
| `trace_id`, span + trace indexes | 1,383,921 | 1,162,812 |
| Total | **3,367,601** | **2,171,040** |

[probe.rs](probe.rs), [ids-small.json](ids-small.json), [ids-real-wildchat.json](ids-real-wildchat.json). [id-controls.json](id-controls.json) also verifies 8,192 synthetic documents with 4,096 repeated arbitrary ASCII/Unicode IDs, duplicate lists and non-hex strings. Do not replace this general format with a UUID-only or collision-prone hash table.

[idreads.rs](idreads.rs) actually traces lookup reads. Existing-column mode performs **144 / 320** sampled lookups, two repetitions, and sees **zero FileHandle calls after setup**, as does the original FST mode. Opening each measured case reads **142,686–7,053,422 / 107,430–2,684,533 bytes** for column mode, versus **198,725–13,005,632 / 137,752–5,039,943** for original FST mode. These are per-case setup ranges, not additive memory figures. The encoded SSTable is already resident after setup; its in-memory search/block decoding is still CPU work and was not timed. The map read/decoding layout is verified separately, not integrated into full queries. Evidence: [id-read-patterns.json](id-read-patterns.json), [analysis.json](analysis.json).

A per-field SSTable replacement through `SegmentPlugin` was **not built or measured**. The pinned Tantivy `termdict/mod.rs` chooses FST versus SSTable by the crate-wide `quickwit` feature; a generic plugin does not replace this builtin per-field reader. The existing-column approach avoids enabling that feature or changing the pin. Product query routing, index creation, merges, deletion filtering, reopen/recovery, purge/export and plugin manifest accounting remain unmeasured.

## 6. Shared text dictionaries and phrase preservation

A naive union FST storing two unrelated field ordinals is a bad real-chat layout: input/output raw dictionaries change from **4,000,656 → 3,835,011** bytes on small, but **28,102,474 → 36,765,216** on real chat. **Reject** the latter's 8,662,742-byte growth. [shared.json](shared.json).

The successful form stores one key → union ordinal FST, field-membership bitmaps, and rank checkpoints every 512 bits. Membership plus rank recovers each field's original local ordinal. Keep the per-field TermInfo arrays, postings and positions. The two-field form saves **1,049,011 / 3,654,959 raw payload bytes**; rebuilt composites and compression give the different net figures above. [shared-rank.json](shared-rank.json).

Extending the same format to `input`, `output`, `w_in`, `w_out` saves **2,809,583 / 8,157,079 raw payload bytes**, including its 144-byte per-segment header/checksum framing. [shared4.json](shared4.json). Every original key's field membership and local ordinal is verified. Error and stitch dictionaries remain separate, and **all input/output/error/stitch positions remain present**. Removing positions is excluded; it would break phrase semantics.

There are two integration possibilities. Direct union access adds bitmap/rank operations and field filtering to automaton traversal. Alternatively, reconstruct each native field FST from the union keys/membership at segment open, then keep Tantivy's original lookup code. [rebuild-fsts.rs](rebuild-fsts.rs) reserialized all **40 field FSTs** and found every result **byte-identical** to its original, proving deterministic native reconstruction from the field key/order data. It does not run the complete union-to-Directory adapter. Cold reconstruction work, the union/native simultaneous memory peak, and steady-state query overhead are **not measured**. Source of check: [fst-rebuild.json](fst-rebuild.json). No shared dictionary query timing or full combined phrase query pass is claimed.

## 7. Adaptive plain/pointer by trace hour: measured twice

[adaptive.rs](adaptive.rs) runs the current planner over every contiguous trace/hour group, builds actual isolated text-only Tantivy indexes for plain and pointer arms, includes owners, recipes, word/stitch fields, previews and stored tails, and measures full per-arm files with stage-2 postings compression. Each pointer text is reconstructed and compared with its complete input. These are isolated group experiments, not addable segment-store savings.

| Isolated group experiment | small | real-wildchat |
| --- | ---: | ---: |
| Documents | 809,982 | 454,445 |
| Trace/hour groups | 90,524 | 146,177 |
| Groups selecting plain by lower bytes | 90,486 | 145,819 |
| Sum of pointer-arm bytes | 1,283,384,332 | 1,150,030,224 |
| Sum of plain-arm bytes | 1,114,674,715 | 1,068,838,015 |
| Sum of minimum arm bytes | 1,114,674,626 | 1,068,836,665 |

The apparent isolated savings are **not** the product saving. Each tiny index pays separate dictionaries/compression framing; full segments share them. I therefore rebuilt full control and adaptive stores from current main using the actual bench loader: pieces enabled, zstd9/1 MiB span docstores, normal commits/merges, no extra final merge. An immutable SHA256(trace ID + zero separator + hour) choice set makes the experimental cutter choose plain for each selected group. Only a scratch copy of core source is changed. [build_adaptive_core.py](build_adaptive_core.py), [choices.py](choices.py), `choices-{dataset}.txt`.

| Full-store W | small control | small adaptive | real control | real adaptive |
| --- | ---: | ---: | ---: | ---: |
| Original physical files | 514,412,247 | 517,883,975 | 578,951,388 | 588,204,350 |
| After exact Stage 2 + schema 13 transformation | 460,549,351 | 448,575,021 | 520,989,972 | 519,207,784 |
| Also compress term/fast at zstd 1 | 447,945,077 | 438,815,649 | 505,371,672 | 506,737,479 |

The measured policy saves only **11,974,330 / 1,782,188** after B; after T it saves **9,129,428 / −1,365,807**. This is evidence against using isolated per-group sums to close the real-chat gap, not proof that every adaptive policy is ineffective. Selection using final global compression, different group boundaries or an online policy is **not measured**.

Both adaptive stores passed Q1–Q8 and P1/C1/C2 once: **16 truth passes + 6 baseline-equal supplemental hashes**. No latency was claimed. Future updates in mixed hours, table ownership/adoption, recovery/retention and online choice-building cost were not tested. The experiment is an initial-load policy, not a complete product feature. Evidence: [adaptive-full-stores.json](adaptive-full-stores.json), [summary.json](summary.json), `adaptive-{dataset}.json`, `adaptive-{dataset}-queries/answers.json`, and `rebuild/*.ingest.json`. Loader files contain incidental timing fields generated by the existing harness; they are not benchmark results used here.

## 8. Additional large saving: docstores at zstd 19

[recompress.rs](recompress.rs) uses pinned Tantivy's real StoreWriter and StoreReader. Every physical serialized document, including deleted documents, is read and rewritten, then compared byte-for-byte. Span block target remains 1 MiB; trace block target remains 16 KiB. The result includes complete index/footer bytes. This also repacks short blocks left by merges, so the result is a **level-19 rewrite**, not an isolated codec-only delta. No external dictionary is used.

All **19 segment docstores** are rewritten and verified at baseline and level 19. The level-19 saving against original files is **9,827,217 / 18,449,429 bytes**. This is disjoint from index/ID/shared transformations and overlaps the adaptive policy's stored-text change, so it is added only to the original-source family. [recompress.json](recompress.json).

| Q4 traced document-block work | small original | small z19 | real original | real z19 |
| --- | ---: | ---: | ---: | ---: |
| Reads | 20 | 20 | 20 | 20 |
| Encoded bytes | 3,884,836 | 3,682,869 | 5,520,235 | 5,076,178 |
| Decoded bytes | 20,910,600 | 20,913,444 | 20,971,834 | 20,967,629 |

[store-read-cost.json](store-read-cost.json), [store_reads.py](store_reads.py). Small has **2,844 more decoded bytes** in this sample; reduced encoded size does not prove faster queries. Repacked full stores passed Q4/Q5/Q7 on each dataset, six truth passes with baseline-equal hashes. Q5/Q7 contributed no matched document-data block reads in this workload. Trace-docstore fetches, more trace sizes and cold zstd CPU parity remain unmeasured.

## 9. The winning arithmetic and smallest supported claim

| Cumulative W layout | small | real-wildchat |
| --- | ---: | ---: |
| B: Stage 2 + schema 13 | 460,543,199 | 520,961,999 |
| + T: retained-range term/fast compression | 447,937,853 | 505,350,145 |
| + I: compact span and trace IDs | 433,482,574 | 493,553,956 |
| + S: four-field union dictionary | 431,390,012 | 487,930,057 |
| + C: 16 KiB zstd-19 index/shared envelopes | 426,359,104 | 483,653,982 |
| + D: zstd-19 rewritten docstores | **416,531,887** | **465,204,553** |
| Estimated manifest membership only: corresponding component L | **416,474,258** | **465,144,067** |
| Real Quickwit 95% L target | **448,915,318** | **466,947,495** |
| Conservative headroom: target − candidate W | **32,383,431** | **1,742,942** |

The component L row subtracts only the unchanged original non-live metadata (**57,629 / 60,486 bytes**) and treats new maps/shared files as live. It is an explicit **layout calculation**, not a measured new manifest. The conservative W comparison avoids needing that assumption to clear the target. Component L would be **11.8652% / 5.3669%** below actual Quickwit L. It also clears the old emulation references; this result does not depend on the real rival being slightly larger.

For real chat, the non-overlapping sum is:

```
520,961,999
− 15,611,854  term/fast with retained contiguous data
− 11,796,189  compact IDs after that compression
−  5,623,899  four-field union after compact IDs
−  4,276,075  raise index/shared codec to level 19
− 18,449,429  rewritten docstores
= 465,204,553
<= floor(491,523,679 × 95 / 100) = 466,947,495
```

**Smallest result justified by the experiments:** no changes for the W byte-only target; for the harder L target, the five transformation families T/I/S/C/D form an inclusion-minimal winning combination among the tested variants. This is not a global minimum over untested formats, every possible field subset or adaptive combinations. No set has yet proved the complete no-slower goal.

| Remove or weaken a transformation; all others kept | real W | real component L | Meets 466,947,495 L target? |
| --- | ---: | ---: | --- |
| No docstore rewrite | 483,653,982 | 483,593,496 | No |
| Index/shared envelopes stay level 1 | 469,480,628 | 469,420,142 | No |
| No shared dictionary | 470,543,296 | 470,482,810 | No |
| Only input/output shared, no `w_in`/`w_out` | 468,170,725 | 468,110,239 | No |
| No compact IDs | 476,419,908 | 476,359,422 | No |
| Only compact span IDs | 470,417,552 | 470,357,066 | No |
| Term/fast plain; shared still compressed | 468,671,414 | 468,610,928 | No |
| Term/fast/shared all plain | 474,274,643 | 474,214,157 | No |

These are sums of measured physical component lengths, including recompressed ablations. Sources: [analysis.json](analysis.json), [shared4-ablation-model.json](shared4-ablation-model.json), [strong-model.json](strong-model.json), [shared4-strong-files.json](shared4-strong-files.json).

Individual codec flags are **not all necessary**. Leaving only `.term` plain still gives **418,049,958 / 466,246,140 W**, with **701,355 bytes** conservative real-chat headroom. Alternatively, retaining stage-2 zstd 1 on `.pos` while keeping the other winning settings gives **418,781,377 / 466,492,754 W**, with **454,741 bytes** real-chat headroom. Those alternatives cannot both be taken together under the target. They offer narrower implementation scope or less change to position decoding, but less room for new metadata. They are byte calculations from the measured files, not integrated reader results. Prefer the largest-headroom candidate for evaluation until cold read costs are measured.

## 10. What remains unmeasured and the next gate

The full requirement remains **OPEN**, not disproved as impossible. The required next artifact is one coherent, versioned implementation and one rebuilt store per dataset. This research has verified lossless blocks, every relevant key/posting list, reconstructable dictionaries, every rewritten serialized document, and selected original/modified query answers. It has **not** executed the final combination as one product store.

Before calling the goal achieved, measure the combined file inventory with fair-disk-4, including new manifests/sidecars; run the broader answer/phrase/filter/aggregate/export suite and alive-doc semantics; exercise deletes, updates, merges, reopen/recovery and retention; and measure cold/open/warm and eviction behavior on a quiet machine. Count all retained caches and native-FST reconstruction against a real admission budget before allocation. The new shared/ID reader integration, refresh/snapshot ownership, concurrent tenants and end-to-end query parity versus baseline/Quickwit are **not measured**. Higher compression cannot be called query-neutral from read bytes alone.

The practical byte findings are firm: the original stage-3 block-cache design has a concrete contiguous-range remedy; the existing ID columns can replace duplicate exact-ID indexes without restricting the ID alphabet; a four-field dictionary beats a naive two-output FST on real chat; and a valid docstore rewrite supplies the largest remaining saving. The adaptive group policy tested here does not close the real-chat gap once term/fast compression is included.

## Reproduction and cleanup

[reproduce.md](reproduce.md) gives commands and dependencies. [analysis.json](analysis.json) and [summary.json](summary.json) are the arithmetic sources; all component manifests include sizes/hashes, and the source/scripts are retained. No real-chat text or query needles are in the report. Private serialized components, copied stores, full rebuilt stores and Quickwit stores are removed after verification; retained experiment JSON contains hashes, counts, sizes, offsets and configuration only.

Docker was started for this task and stopped afterwards. Containers were stopped/removed only through IDs read from this task's cidfiles. The two datasets used seven owned container IDs including the failed readiness attempt. The final `quickwit/cleanup.json` covers the last invocation's four IDs; the earlier invocation's three removals ran in its same `finally` cleanup path and are listed in `quickwit/runtime.json`. This is execution-path evidence, not a retained post-removal Docker inspect for all seven IDs. No Docker application process remained in the final process check. The downloaded image remains cached. [audit.json](audit.json) records final repository/input/source verification, cleanup and artifact provenance.
