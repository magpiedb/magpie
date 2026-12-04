# Disk step T: the integration patch (lands after disk stage 2 merges)

This is the exact patch that wires the range cache (`crates/core/src/disk_ranges.rs`, decisions in
`docs/disk/t-decisions.md`) into disk stage 2. It is written against the stage-2 branch `t3/compress-postings-blocks`
at `b7556b341b47358741bae8fdba93969b52e71ed7` and was applied and checked in a scratch worktree of that commit
("Checked" below). If stage 2 moves before it merges, apply the same changes to its final `packed.rs`: the patch
touches only the places named here.

## What changes, file by file

| File | Change |
|---|---|
| `crates/core/src/lib.rs` | `mod disk_ranges;` |
| `crates/core/src/packed.rs` | `.term` and `.fast` are packed too (`packs`); a read of one of them with a zstd block in it is a whole range of the range cache (`read_range`, `fill`, `unzip`); the `Cache` of a store holds the `RangeCache` and its `Budget` (`RANGE_BUDGET` 128 MiB, `RANGE_KEEP` 64 MiB), so no caller of `Packed::new` changes; `Counts` reports the range cache; `PackedFile` gets a `FileId` per parse and forgets it when it drops; three new unit tests; the unit test that said `.term`/`.fast` stay plain now says they are packed |
| `crates/core/src/store.rs` | `testing::RangeCounts`, `testing::RANGE_BUDGET`, `testing::RANGE_KEEP` (the counts are already in `testing::packed_counts`) |
| `crates/core/src/dir.rs` | no change: `Pinned` and `IndexDir` hand every read to `Packed`, which owns the range cache; durability and the fence are untouched |
| `crates/core/tests/packed.rs` | `packed_files` lists `.term` and `.fast` too (the layout checks and the "older build" unpacker cover them); the refusal of plain files may name any of the four kinds |

Why the `Cache` holds the range cache: every way to a store's files already makes one `packed::Cache` per store
and passes it to `Packed::new` (the writer's `open_index`/`create_index`, `Store::read_only`, `internals::open_index`,
the S3 reader through `Store::open_on`). Putting the `RangeCache` inside it gives every one of those ways the range
cache with no change of `store.rs`'s open paths, one budget per store, and the same file identity rule (a
`PackedFile` per (name, stored length, tail), D-T-2).

## Companion steps of the same merge (not in the patch: they are decisions)

1. **The compatibility number** (D-T-12). Packed `.term`/`.fast` files are a new file format: `SCHEMA_VERSION`
   15 in `crates/core/src/span.rs` (or one number if T ships with I and S), with every place that has the number
   (`crates/core/AGENTS.md`, "File format": `door.rs` `the_numbers_of_tantivy_and_of_the_store_change_together`,
   `tests/scores.rs` `old_scores_stay_valid`, `tests/pieces.rs` the two refusal tests, `tests/packed.rs` the
   `to13`-style edits of its refusal test), and the release fixtures `testdata/stores/` made again by a decision
   (D255). The door then refuses a stage-2 store (14) before it changes a byte.
2. **The docs**: `packed.rs`'s header (in the patch), `crates/core/docs/agent-storage.md` (the cache of a store is
   now 16 MiB of blocks plus up to 128 MiB of ranges), a FINDINGS section with the bytes saved and the measured
   peaks, PLAN entries for D-T-1 to D-T-12.

## Open items the integration must close before T can ship (design sections 5, 9, 11, 12)

- **Merges under the budget.** A merge reads every source segment's word lists and columns as whole ranges and
  holds them while it runs; they are charged to the same per-store budget as the queries. Measure the charged peak
  of the final merge of `small` and `real-wildchat` (`testing::packed_counts(..).range_peak`); a refusal there is a
  normal-path failure and stops T (no silent fallback, no thread-name rule in the contract: design section 5).
- **The cost of a hit.** A hit takes the cache's lock, a lookup (O(log n)) and one small allocation (the
  `OwnedBytes` handle); a read of the plain file was an mmap slice. `results/disk-t/real-small.json` has the count
  of `.term`/`.fast` reads per query; the quiet paired timing gate (design section 12) decides. A measured
  mitigation, if needed: one recent range per file kept in the `PackedFile` and sliced with no lock (it counts as a
  holder, so it stays charged).
- **A process-wide quota** above the per-store budgets (design section 9: 1 GiB test parameter for the affected
  pools; the server can open many stores), and alignment with the gate-6 memory contract.
- **The zstd context.** Measure the C memory of a decompression context (and the per-thread contexts that stage 2
  keeps) and replace the 160 KiB estimate (D-T-10).
- **Cold and warm timing** of Q1–Q8 and the supplemental queries, paired against stage 2 on a quiet machine on AC
  power (root `AGENTS.md`, rule 2); no claim of speed until then.
