# Disk step T, part 1: decisions of the range cache

Branch `t3/disk-t-ranges`, 2026-12-04. The code: `crates/core/src/disk_ranges.rs` (not in `lib.rs` yet) and its tests
`crates/core/tests/disk_ranges.rs`. The integration into disk stage 2 (`packed.rs`, `store.rs`, `lib.rs`; no change of
`dir.rs`) is in `docs/disk/t-integration.md`; it lands after stage 2 merges. The design is section 5 of
`~/magpie-work-notes/2026-12-04/magpie-disk-steps-design.md`; the reason is F82 (`results/disk-stage4/report.md`,
section 4): with a block cache only, Tantivy's repeated reads of whole `.fast` columns cost seconds of copies per query.

The main session moves these decisions to `docs/PLAN.md` at merge (as D-numbers of its choice). Numbers below come
from the commands in "Proof"; a number with no source is marked OPEN.

## Decisions

**D-T-1. A cache of whole logical ranges, not of blocks, for `.term` and `.fast`.** A read of a packed `.term` or
`.fast` file with a zstd block in it is ONE range of the cache: unpacked once into one allocation of its exact
length, and every later read of the same range, or of a range inside it, gets a slice of that allocation (no
unpack, no copy). Why: Tantivy reads a column or a word list as one contiguous range and keeps the bytes as long as
its reader lives; a block cache gives it a new `Vec` put together from blocks at every read (stage 3 NO-GO, F82). A
range of raw blocks only stays the folder's bytes (mmap, no copy, nothing charged), as in stage 2.

**D-T-2. The key is `(FileId, start, end)`; a `FileId` is one opened immutable file.** `FileId::new` is never
reused in a process. The opener makes a new one for every file whose identity it did not check to be the same: in
stage 2 that is a new `PackedFile` (a new parse: the same name with another tail or another length is another
file); on S3 the object of a manifest generation. So two stores with the same segment file name, a file made
again, or a replaced S3 object never find each other's bytes, and a path alone is never a key. Tested:
`files_are_told_apart_by_their_id`; planted M1 (every open the same id) fails it.

**D-T-3. Containment, never widening; the findable ranges are an antichain.** A read inside a findable range is a
hit on that range (the one with the largest start at or before the read's start: in an antichain the ends grow
with the starts, so it is the only candidate; O(log n)). A read that only overlaps findable ranges is a range of
its own, charged on its own: the cache never joins or widens ranges (that could double pinned memory). When a new
range holds older ones, they leave the index ("displaced"); when a range finishes inside a range that another
builder kept first, it is not kept ("not_kept"). So two copies of the same bytes exist only while a reader still
holds the older one, and that one stays charged (D-T-5). Tested: `a_repeat_and_a_read_inside_share_one_allocation`,
`overlapping_ranges_are_charged_alone_and_served_right`, `a_larger_range_displaces_the_ranges_inside_it`,
`a_range_built_inside_a_newer_kept_range_is_not_kept`; planted M2 (an overlap served from the wrong range) and M3
(no displacement) fail them.

**D-T-4. The charge comes before the allocation, and nothing grows after it.** A miss charges the range's length
plus `ENTRY_COST` (256 bytes) plus, for the first range of a file, `FILE_COST` (512 bytes) to the `Budget`, then
allocates the range as one `Arc<[MaybeUninit<u8>]>` of its exact length and lets the filler write it in place
(`Sink::put`, or `Sink::put_with` for a decoder that writes into a slice). A filler charges its scratch before it
allocates it: `Sink::reserve` (a decoder context, the stored bytes of a block when the folder allocates them) and
`Sink::scratch` (a charged buffer: the first or last block a range cuts). There is no `Vec` that grows and no copy
from a temporary buffer into the range. The bookkeeping that `ENTRY_COST` covers was measured at 111 bytes per
range (8,000 ranges, `the_cost_of_an_entry_covers_its_bookkeeping`). Tested with an allocator that compares, at
EVERY allocation, the bytes allocated since the start with the bytes charged
(`every_allocation_is_charged_before_it_is_made`: at most 925 bytes above the charge over 3,000 mixed reads, the
uncharged handles of the test); planted M4 (a lease not charged) fails it with 26,239,752 bytes above the charge.

**D-T-5. A lease is the cache's own reference plus its charge; the charge goes only with the memory.** The cache
keeps one `Arc<[u8]>` per range; every read gets an `OwnedBytes` made from a clone of it, so `Arc::strong_count >
1` means a reader (or a slice of one, of any age) holds the range. A held range is never evicted. When a range
leaves the index while held (its file closed: `forget`; `clear`; displaced; the cache dropped), it moves with its
charge to the budget's retired list, and `Budget::sweep` (run before any refusal, and by callers) frees the memory
and the charge together once no reader holds it. So the charged bytes are never fewer than the bytes the cache's
ranges hold, also after the cache itself is gone (a searcher can outlive a store's cache). Why not a lease that
frees itself when the last `OwnedBytes` drops: `OwnedBytes::new` needs a `StableDeref` type, and the trait
(`stable_deref_trait`) is not a dependency of `magpiedb` (no Cargo edit in this step); `Arc<[u8]>` is
`StableDeref`. The cost: a charge can stay up to the next sweep after the last reader let go (never the other way).
If this lag matters in measurements, the fix is one dependency (`stable_deref_trait`, already in the tree through
`ownedbytes`) and a backing type whose drop gives the charge back. Tested:
`a_lease_outlives_eviction_forget_clear_and_the_cache`; planted M5 (eviction of a leased range) and M6 (charge
given back on forget while held) fail.

**D-T-6. Eviction takes only ranges that no reader holds, least recently used first.** After a miss, while the
findable bytes are above `keep` (planned: 64 MiB), and while a charge does not fit the budget (planned: 128 MiB),
the cache evicts the unheld range with the oldest use. A hit marks the use with a counter in its slot (no
allocation on a hit); eviction scans the slots (O(entries); entries at the planned budget: see "Proof"). Tested:
`pressure_evicts_only_ranges_that_no_reader_holds`; planted M5 and M7 (newest first) fail it.

**D-T-7. Refusal is an error, before anything is made.** When a charge does not fit after eviction and a sweep,
the read is refused with an `io::Error` of kind `OutOfMemory` that says how many bytes are charged and held. Never
empty bytes, other bytes, or bytes with no charge; the filler does not run. A read larger than the whole budget is
refused at once and evicts nothing. There is no "uncached path": the bytes of a range cannot be produced without
the memory of the range, so an uncached read would need the same charge. A refusal on a normal-client workload
is a release-gate failure of T, never a reason to raise the cap silently (design section 5). Tested:
`a_read_that_does_not_fit_is_refused`; planted M8 (made anyway, uncharged) and M9 (a hopeless read evicts first)
fail it.

**D-T-8. One builder per range, no lock while it fills, nothing left by a failure.** A read inside a range being
built (or of the same range) waits for its builder on a condition variable and then reads it as a hit. The cache's
lock is never held while the filler reads or unpacks (I/O and zstd run with no lock). A filler that returns an
error or panics leaves nothing: a guard takes its pending entry out and wakes the waiters, its charges go back
(they are values that drop), no entry says "done", and a waiter then builds the range itself. Tested:
`concurrent_misses_of_one_range_build_it_once`, `no_lock_is_held_while_a_filler_runs`,
`a_failed_or_panicking_filler_leaves_nothing`; planted M10 (no wait) and M11 (charge of a failed fill not given
back) fail them.

**D-T-9. Whole or nothing.** A filler must write exactly the range's length, in order; a short or long write is
an error and the bytes are never shown (the range is `assume_init` only after all bytes were written). Tested:
`a_short_or_long_fill_is_an_error`; planted M12 fails it.

**D-T-10. What the budget does not count.** (1) The `OwnedBytes` handle of each read: one `Arc` of 32 bytes,
owned by the reader, as for any Tantivy read. (2) The allocator's own slack per allocation. (3) Memory that a C
library takes without Rust's allocator: zstd's decompression context. The stage-2 filler charges a fixed estimate
(`DECODER_COST`, 160 KiB) while it unpacks; the per-thread context that stage 2 keeps after the fill is not charged
(OPEN: measure it with `vmmap` or zstd's own size function at integration). (4) Tantivy's own structures built from
the bytes (a column reader's metadata).

**D-T-11. Tiny reads are ranges like the others.** Footers, the one-byte prefetch of the last byte of each file
(`prefetch_tails`), and small dictionary blocks become ranges with their own entry cost when no larger range holds
them, and are displaced when one does. The real store shows how many there are ("Proof").

**D-T-12. Compatibility.** Packing `.term` and `.fast` changes the file format: at integration it takes a new
`SCHEMA_VERSION` (the design proposes 15 after stage 2's 14, or one number if T, I and S ship together), assigned
centrally at merge, with the door refusing other numbers and the release fixtures made again by decision (D255).
This part (the cache) changes no file.

## Proof

All runs on this Mac, 2026-12-04, Rust 1.99.1, Tantivy 0.27.0, a busy shared machine (other agents' builds): no
time below is a timing result.

### Contract tests and planted bugs

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
cargo test --release -p magpiedb --test disk_ranges -- --test-threads=2
```

OPEN until the cargo run below is recorded.

Planted bugs: `/tmp/t-ranges/plant.py` (copied into `results/disk-t/plant.py`) applies each mutation to the module in
one scratch worktree, runs the tests that must fail, then restores the module and runs all of them. Results:
`results/disk-t/planted.json`.

### The real `.term` and `.fast` reads of a store built from `small`

OPEN until the run below is recorded.
