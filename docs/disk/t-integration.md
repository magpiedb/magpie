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
  `OwnedBytes` handle); a read of the plain file was an mmap slice. Tantivy re-reads a few `.fast` ranges very
  often (a stopped first run of `real_store_reads` saw one 2.9 MB range about 100,000 times; not kept as a result).
  OPEN: the reads per query (`real_store_reads` writes them), then the quiet paired timing gate (design section 12). A measured
  mitigation, if needed: one recent range per file kept in the `PackedFile` and sliced with no lock (it counts as a
  holder, so it stays charged).
- **A process-wide quota** above the per-store budgets (design section 9: 1 GiB test parameter for the affected
  pools; the server can open many stores), and alignment with the gate-6 memory contract.
- **The zstd context.** Measure the C memory of a decompression context (and the per-thread contexts that stage 2
  keeps) and replace the 160 KiB estimate (D-T-10).
- **Cold and warm timing** of Q1–Q8 and the supplemental queries, paired against stage 2 on a quiet machine on AC
  power (root `AGENTS.md`, rule 2); no claim of speed until then.

## Checked

On a scratch worktree of stage 2 at `b7556b3` with this patch and `disk_ranges.rs` copied in (2026-12-04, a busy
machine; commands run there with `CARGO_TARGET_DIR` shared):

| Command | Result |
|---|---|
| `cargo check -p magpiedb --all-targets` | compiles (zstd's `decompress_to_buffer` takes the `&mut [u8]` of `Sink::put_with`); 4 dead-code warnings of helpers only tests call, fixed on the branch with `#[allow(dead_code)]` |
| `cargo test --release -p magpiedb --lib packed -- --test-threads=2` | 11 passed, the 3 new T tests among them (a column range unpacked once and shared, a damaged column block refused every time, a range over the budget refused) |
| `cargo test --release -p magpiedb --test packed -- --test-threads=2` | 7 passed: real stores with packed `.term`/`.fast` read through the range cache (merges, replay, damage, the refusal of older stores) |
| `cargo test --release -p magpiedb --no-fail-fast -- --test-threads=2` | 30 test binaries: 383 passed, 1 failed, 23 ignored (`results/disk-t/integration-core-suite.txt`). The model test passed. The one failure: `a_later_build_keeps_the_release_fixtures` (below) |

The fixture failure is the expected one, and the reason for companion step 1: the stage-2 release fixture
(`testdata/stores/v14-*`) has plain `.term` files, and the patched reader refuses it with an error that names the
file ("<segment>.term: packed index file: no packed tail"), never with other answers. With the new number the door refuses
it first; then the fixtures are made again by a decision.

## The patch

Apply on stage 2 (`git apply`), then copy `crates/core/src/disk_ranges.rs` from this branch.

```diff
diff --git a/crates/core/src/lib.rs b/crates/core/src/lib.rs
index cbd9e0c..8e57339 100644
--- a/crates/core/src/lib.rs
+++ b/crates/core/src/lib.rs
@@ -21,6 +21,8 @@ mod dir;
 mod door;
 #[cfg(test)]
 mod disk;
+/// Disk step T: the cache of whole ranges of the packed `.term` and `.fast` files (D-T-1 to D-T-12).
+mod disk_ranges;
 mod export;
 #[cfg(any(test, feature = "test-pieces-by-hand"))]
 mod hand;
diff --git a/crates/core/src/packed.rs b/crates/core/src/packed.rs
index 141838d..ed187d5 100644
--- a/crates/core/src/packed.rs
+++ b/crates/core/src/packed.rs
@@ -1,11 +1,14 @@
 //! Packed index files (stage 2 of the disk plan; D-s2-1 to D-s2-9 in docs/PLAN.md, F-stage2 in docs/FINDINGS.md).
 //!
-//! Tantivy's postings (`.idx`) and positions (`.pos`) files of both indexes are kept on disk in blocks of 16 KiB of
-//! the bytes that Tantivy wrote (the "logical" bytes of the file). Each block is packed on its own with zstd level 1,
-//! or kept raw when packing does not save more than `PAYS` bytes. Every other file (`.term`, `.fast`, `.store`,
-//! `.fieldnorm`, `.del`, `meta.json`, `.managed.json`, the locks) is written and read byte for byte as before: the
-//! offline probe found that packing `.fast` or `.term` with only a block cache costs seconds per query (Tantivy reads
-//! whole columns again and again), and that `.store` is packed already.
+//! Tantivy's postings (`.idx`), positions (`.pos`), word lists (`.term`) and columns (`.fast`) files of both indexes
+//! are kept on disk in blocks of 16 KiB of the bytes that Tantivy wrote (the "logical" bytes of the file). Each block
+//! is packed on its own with zstd level 1, or kept raw when packing does not save more than `PAYS` bytes. Every other
+//! file (`.store`, `.fieldnorm`, `.del`, `meta.json`, `.managed.json`, the locks) is written and read byte for byte as
+//! before (`.store` is packed already). The offline probe found that packing `.fast` or `.term` with only a block
+//! cache costs seconds per query (Tantivy reads whole columns again and again): a read of a `.term` or `.fast` file
+//! with a zstd block in it is a whole range of the range cache (disk step T, `disk_ranges.rs`, D-T-1 to D-T-12),
+//! unpacked once into one allocation, charged to the store's range budget before it is made, and shared by every
+//! later read of it or of a range inside it.
 //!
 //! `Packed` is a Tantivy `Directory` over the folder of one index. Tantivy writes and reads the logical bytes only:
 //! a packed file is made by `open_write` (Tantivy writes a file once, from its start to its end) and read by
@@ -64,6 +67,8 @@ use tantivy::directory::{
 };
 use tantivy::HasLen;
 
+use crate::disk_ranges::{Budget, FileId, RangeCache, Scratch, Sink};
+
 /// Logical bytes per block (D-s2-2).
 pub(crate) const BLOCK: usize = 16 << 10;
 /// The zstd level of the blocks this build writes (D-s2-2). The level is stored in the tail of each file, and a
@@ -74,6 +79,14 @@ pub(crate) const LEVEL: i32 = 1;
 pub(crate) const PAYS: usize = 24;
 /// The cache of unpacked blocks of one store, in bytes (D-s2-4).
 pub const CACHE_BYTES: usize = 16 << 20;
+/// The budget of the whole ranges of the `.term` and `.fast` files of one store (disk step T, D-T-4, D-T-6): every
+/// range is charged to it before it is made, also while a reader holds it after the cache let it go.
+pub const RANGE_BUDGET: usize = 128 << 20;
+/// Of that budget, the bytes of ranges that no reader holds that the cache keeps findable (least recently used out).
+pub const RANGE_KEEP: usize = 64 << 20;
+/// The memory of one zstd decompression context, charged while a filler of the range cache unpacks (D-T-10). zstd
+/// takes it from C's allocator, which a count of Rust's allocations does not see: an estimate, not a measurement.
+const DECODER_COST: usize = 160 << 10;
 
 const HEAD_MAGIC: &[u8; 8] = b"MAGPIEPK";
 const TAIL_MAGIC: &[u8; 8] = b"MAGPIEPE";
@@ -84,9 +97,15 @@ const TAIL: usize = 52;
 const RAW: u32 = 0;
 const ZSTD: u32 = 1;
 
-/// The files of a segment that are packed: postings and positions.
+/// The files of a segment that are packed: postings, positions, word lists and columns.
 pub(crate) fn packs(path: &Path) -> bool {
-    matches!(path.extension().and_then(|e| e.to_str()), Some("idx" | "pos"))
+    matches!(path.extension().and_then(|e| e.to_str()), Some("idx" | "pos" | "term" | "fast"))
+}
+
+/// The packed files that Tantivy reads as whole ranges and keeps (a word list, a column): read through the range
+/// cache (disk step T, D-T-1).
+fn ranged(path: &Path) -> bool {
+    matches!(path.extension().and_then(|e| e.to_str()), Some("term" | "fast"))
 }
 
 fn u32_at(b: &[u8], at: usize) -> u32 {
@@ -263,6 +282,12 @@ pub struct Counts {
     pub held: u64,
     pub peak: u64,
     pub budget: u64,
+    /// The range cache of the `.term` and `.fast` files (disk step T): what it did, and its budget now.
+    pub ranges: crate::disk_ranges::Counts,
+    pub range_charged: u64,
+    pub range_peak: u64,
+    pub range_budget: u64,
+    pub range_refusals: u64,
 }
 
 #[derive(Default)]
@@ -289,6 +314,8 @@ pub struct Cache {
     assembled: AtomicU64,
     merge_reads: AtomicU64,
     last_hits: AtomicU64,
+    /// The whole ranges of the `.term` and `.fast` files (disk step T).
+    ranges: RangeCache,
 }
 
 impl fmt::Debug for Cache {
@@ -299,6 +326,12 @@ impl fmt::Debug for Cache {
 
 impl Cache {
     pub fn new(budget: usize) -> Arc<Cache> {
+        Cache::with_ranges(budget, &Budget::new(RANGE_BUDGET), RANGE_KEEP)
+    }
+
+    /// A cache whose range cache charges `ranges` (which other pools may share) and keeps `keep` bytes of ranges that
+    /// no reader holds findable.
+    pub fn with_ranges(budget: usize, ranges: &Arc<Budget>, keep: usize) -> Arc<Cache> {
         Arc::new(Cache {
             budget,
             lru: Mutex::default(),
@@ -311,6 +344,7 @@ impl Cache {
             assembled: AtomicU64::new(0),
             merge_reads: AtomicU64::new(0),
             last_hits: AtomicU64::new(0),
+            ranges: RangeCache::new(ranges, keep),
         })
     }
 
@@ -329,6 +363,11 @@ impl Cache {
             held: l.bytes as u64,
             peak: l.peak as u64,
             budget: self.budget as u64,
+            ranges: self.ranges.counts(),
+            range_charged: self.ranges.budget().charged() as u64,
+            range_peak: self.ranges.budget().peak() as u64,
+            range_budget: self.ranges.budget().cap() as u64,
+            range_refusals: self.ranges.budget().refusals(),
         }
     }
 
@@ -445,6 +484,9 @@ pub(crate) struct PackedFile {
     /// The head was read and is right (with the first read of block 0).
     head_checked: AtomicBool,
     cache: Arc<Cache>,
+    /// A `.term` or `.fast` file: its id in the range cache (D-T-2). A new id for every parse, so a file made again
+    /// with the same name (another tail, another length) never finds the ranges of the old one.
+    range: Option<FileId>,
 }
 
 impl fmt::Debug for PackedFile {
@@ -456,6 +498,10 @@ impl fmt::Debug for PackedFile {
 impl Drop for PackedFile {
     fn drop(&mut self) {
         self.cache.forget(self.id);
+        if let Some(id) = self.range {
+            // Ranges that readers still hold stay charged until they let go (D-T-5).
+            self.cache.ranges.forget(id);
+        }
     }
 }
 
@@ -541,6 +587,7 @@ impl PackedFile {
             entries,
             raw,
             cache: cache.clone(),
+            range: ranged(path).then(FileId::new),
         })
     }
 
@@ -641,6 +688,83 @@ impl PackedFile {
     }
 }
 
+impl PackedFile {
+    /// A read of a `.term` or `.fast` file (disk step T). Raw blocks only: the bytes of the folder, as for any packed
+    /// file (no copy; mmap pages are not charged). With a zstd block: a whole range of the range cache, unpacked once
+    /// and shared by every later read of it or inside it (D-T-1).
+    fn read_range(&self, id: FileId, r: Range<usize>) -> io::Result<OwnedBytes> {
+        let (first, last) = (r.start >> self.shift, (r.end - 1) >> self.shift);
+        if self.entries[first..=last].iter().all(|e| !e.zstd) {
+            for i in (first..=last).filter(|&i| !self.is_checked(i)) {
+                self.raw_block(i)?;
+            }
+            let at = |i: usize| i << self.shift;
+            let from = self.entries[first].off as usize + (r.start - at(first));
+            let to = self.entries[last].off as usize + (r.end - at(last));
+            return self.raw.read_bytes(from..to);
+        }
+        self.cache.ranges.read(id, r, |s| self.fill(s))
+    }
+
+    /// Writes the logical bytes of a range into its one allocation (D-T-4): a zstd block that lies whole in the range
+    /// is unpacked in place; a first or last block that the range cuts is unpacked into one charged block of scratch
+    /// (its checksum covers the whole block). The decoder context and each block's stored bytes are charged before
+    /// they are used (a read of the remote folder allocates them).
+    fn fill(&self, s: &mut Sink<'_>) -> io::Result<()> {
+        let (start, end) = (s.start(), s.start() + s.len());
+        let (first, last) = (start >> self.shift, (end - 1) >> self.shift);
+        let at = |i: usize| i << self.shift;
+        let _decoder = s.reserve(DECODER_COST)?;
+        let mut cut: Option<Scratch> = None;
+        for i in first..=last {
+            let e = self.entries[i];
+            let len = (self.logical - at(i)).min(1 << self.shift);
+            let (from, to) = (start.max(at(i)) - at(i), end.min(at(i) + len) - at(i));
+            let _input = s.reserve(e.stored as usize)?;
+            if !e.zstd {
+                let b = self.raw_block(i)?;
+                s.put(&b[from..to])?;
+            } else if from == 0 && to == len {
+                let src = self.stored(i)?;
+                s.put_with(len, |out| self.unzip(i, &src, out))?;
+            } else {
+                let src = self.stored(i)?;
+                if cut.is_none() {
+                    cut = Some(s.scratch(1 << self.shift)?);
+                }
+                let w = cut.as_mut().expect("made above");
+                w.buf.clear();
+                w.buf.resize(len, 0); // within the charged capacity: len <= the block size
+                self.unzip(i, &src, &mut w.buf)?;
+                s.put(&w.buf[from..to])?;
+            }
+        }
+        Ok(())
+    }
+
+    /// Unpacks zstd block `i` into `out` (exactly its logical length) and checks its checksum.
+    fn unzip(&self, i: usize, src: &[u8], out: &mut [u8]) -> io::Result<()> {
+        let n = UNZIP.with(|z| -> io::Result<usize> {
+            let mut z = z.borrow_mut();
+            if z.is_none() {
+                *z = Some(zstd::bulk::Decompressor::new()?);
+            }
+            z.as_mut().expect("made above").decompress_to_buffer(src, out)
+        });
+        match n {
+            Ok(n) if n == out.len() => {}
+            Ok(n) => return Err(damaged(&self.path, format!("block {i} (zstd): unpacks to {n} bytes, not {}", out.len()))),
+            Err(err) => return Err(damaged(&self.path, format!("block {i} (zstd): {err}"))),
+        }
+        if crc32fast::hash(out) != self.entries[i].crc {
+            return Err(damaged(&self.path, format!("block {i} (zstd): its checksum is wrong")));
+        }
+        self.cache.unpacked.fetch_add(1, Relaxed);
+        self.cache.unpacked_bytes.fetch_add(out.len() as u64, Relaxed);
+        Ok(())
+    }
+}
+
 impl FileHandle for PackedFile {
     fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
         if r.start > r.end || r.end > self.logical {
@@ -649,6 +773,9 @@ impl FileHandle for PackedFile {
         if r.is_empty() {
             return Ok(OwnedBytes::empty());
         }
+        if let Some(id) = self.range {
+            return self.read_range(id, r);
+        }
         let (first, last) = (r.start >> self.shift, (r.end - 1) >> self.shift);
         let at = |i: usize| i << self.shift;
         let merging = on_merge_thread();
@@ -938,14 +1065,14 @@ mod tests {
 
     /// Other files are not packed: their bytes on disk are the bytes written.
     #[test]
-    fn only_postings_and_positions_are_packed() {
+    fn only_postings_positions_word_lists_and_columns_are_packed() {
         let (d, ram) = dir();
         let data = bytes(3 * BLOCK, true, 5);
-        for name in ["a.term", "a.fast", "a.store", "a.fieldnorm", "a.1.del", "x.json"] {
+        for name in ["a.store", "a.fieldnorm", "a.1.del", "x.json"] {
             write(&d, name, &data, 4096);
             assert_eq!(ram.atomic_read(Path::new(name)).unwrap(), data, "{name}");
         }
-        for name in ["a.idx", "a.pos"] {
+        for name in ["a.idx", "a.pos", "a.term", "a.fast"] {
             write(&d, name, &data, 4096);
             assert_ne!(ram.atomic_read(Path::new(name)).unwrap(), data, "{name}");
             assert_eq!(&d.get_file_handle(Path::new(name)).unwrap().read_bytes(0..data.len()).unwrap()[..], &data[..]);
@@ -1159,4 +1286,82 @@ mod tests {
         drop((h, h2));
         assert_eq!(cache.counts().held, 0, "the blocks of a closed file stay in the cache");
     }
+
+    /// Disk step T: a `.term` or `.fast` range with a zstd block is unpacked once into one allocation; a repeat and a
+    /// read inside get that memory (no unpack, no copy); every range of every size reads back byte for byte; a range of
+    /// raw blocks only is the folder's bytes and charges nothing.
+    #[test]
+    fn a_column_range_is_unpacked_once_and_shared() {
+        let (d, _) = dir();
+        let n = 9 * BLOCK + 77;
+        let data = mixed(n);
+        write(&d, "c.fast", &data, 4096);
+        let h = d.get_file_handle(Path::new("c.fast")).unwrap();
+        for r in ranges(n) {
+            assert_eq!(&h.read_bytes(r.clone()).unwrap()[..], &data[r.clone()], "{r:?}");
+        }
+        let (_, ram2) = dir();
+        let d2 = Packed::new(ram2, &Cache::new(CACHE_BYTES));
+        write(&d2, "w.term", &data, 1 << 20);
+        let h2 = d2.get_file_handle(Path::new("w.term")).unwrap();
+        let whole = h2.read_bytes(0..n).unwrap();
+        let unpacked = d2.cache.counts().unpacked;
+        let again = h2.read_bytes(0..n).unwrap();
+        let inside = h2.read_bytes(BLOCK - 3..5 * BLOCK + 9).unwrap();
+        assert_eq!(again.as_slice().as_ptr(), whole.as_slice().as_ptr(), "a repeat is the same memory");
+        assert_eq!(inside.as_slice().as_ptr() as usize, whole.as_slice().as_ptr() as usize + BLOCK - 3);
+        assert_eq!(&inside[..], &data[BLOCK - 3..5 * BLOCK + 9]);
+        let c = d2.cache.counts();
+        assert_eq!(c.unpacked, unpacked, "no block unpacked again: {c:?}");
+        assert_eq!((c.ranges.fills, c.ranges.hits_exact, c.ranges.hits_inside), (1, 1, 1), "{c:?}");
+        assert!(c.range_charged >= n as u64, "{c:?}");
+        // Block 1 of `mixed` is raw (incompressible): a read inside it is the folder's bytes, not a range.
+        let before = d2.cache.counts().ranges;
+        let raw = h2.read_bytes(BLOCK + 10..2 * BLOCK - 10).unwrap();
+        assert_eq!(&raw[..], &data[BLOCK + 10..2 * BLOCK - 10]);
+        assert_eq!(d2.cache.counts().ranges.fills, before.fills);
+        // A range that readers hold stays charged after its file is closed; it is given back when they let go.
+        drop((h2, again, inside));
+        assert!(d2.cache.counts().range_charged >= n as u64);
+        drop(whole);
+        d2.cache.ranges.budget().sweep();
+        assert_eq!(d2.cache.counts().range_charged, 0);
+    }
+
+    /// Disk step T: a damaged zstd block of a `.fast` file fails every read that needs it, with an error that names the
+    /// file, and leaves no range behind (no read gets other bytes, the next read fails again).
+    #[test]
+    fn a_damaged_column_block_is_refused_every_time() {
+        let n = 6 * BLOCK + 5;
+        let data = bytes(n, true, 12);
+        let (d, ram) = dir();
+        write(&d, "f.fast", &data, 1 << 20);
+        let mut b = ram.atomic_read(Path::new("f.fast")).unwrap();
+        b[HEAD + 3] ^= 0x10; // block 0, zstd
+        let ram = RamDirectory::create();
+        ram.atomic_write(Path::new("f.fast"), &b).unwrap();
+        let d = Packed::new(ram, &Cache::new(CACHE_BYTES));
+        let h = d.get_file_handle(Path::new("f.fast")).unwrap();
+        for _ in 0..2 {
+            let e = h.read_bytes(0..n).unwrap_err();
+            assert!(e.to_string().contains("f.fast"), "{e}");
+            assert!(h.read_bytes(10..20).is_err());
+        }
+        assert_eq!(&h.read_bytes(BLOCK..3 * BLOCK).unwrap()[..], &data[BLOCK..3 * BLOCK]);
+        let c = d.cache.counts();
+        assert_eq!(c.ranges.entries, 1, "only the good range is kept: {c:?}");
+    }
+
+    /// Disk step T: a range that does not fit the range budget is refused with an error, never other bytes.
+    #[test]
+    fn a_column_range_over_the_budget_is_refused() {
+        let ram = RamDirectory::create();
+        let d = Packed::new(ram, &Cache::with_ranges(CACHE_BYTES, &Budget::new(4 * BLOCK), 4 * BLOCK));
+        let data = bytes(8 * BLOCK, true, 13);
+        write(&d, "g.fast", &data, 1 << 20);
+        let h = d.get_file_handle(Path::new("g.fast")).unwrap();
+        let e = h.read_bytes(0..8 * BLOCK).unwrap_err();
+        assert_eq!(e.kind(), io::ErrorKind::OutOfMemory, "{e}");
+        assert_eq!(d.cache.counts().range_refusals, 1);
+    }
 }
diff --git a/crates/core/src/store.rs b/crates/core/src/store.rs
index d3aa6ef..5301643 100644
--- a/crates/core/src/store.rs
+++ b/crates/core/src/store.rs
@@ -663,6 +663,11 @@ pub mod testing {
     pub use crate::packed::Counts as PackedCounts;
     /// The cache of one store, in bytes.
     pub use crate::packed::CACHE_BYTES as PACKED_CACHE_BYTES;
+    /// What the range cache of the packed `.term` and `.fast` files of a store did (disk step T, disk_ranges.rs): in
+    /// `PackedCounts::ranges`.
+    pub use crate::disk_ranges::Counts as RangeCounts;
+    /// The range budget of one store and the bytes of unheld ranges it keeps findable (disk step T).
+    pub use crate::packed::{RANGE_BUDGET, RANGE_KEEP};
 
     pub fn packed_counts(st: &super::Store) -> PackedCounts {
         st.packed.counts()
diff --git a/crates/core/tests/packed.rs b/crates/core/tests/packed.rs
index 66071d1..aa16181 100644
--- a/crates/core/tests/packed.rs
+++ b/crates/core/tests/packed.rs
@@ -196,13 +196,13 @@ fn unpack(b: &[u8]) -> std::result::Result<(Vec<u8>, usize, usize), String> {
     Ok((out, raw, zstd))
 }
 
-/// The `.idx` and `.pos` files of both indexes of a store folder.
+/// The packed files of both indexes of a store folder: `.idx`, `.pos`, and (disk step T) `.term`, `.fast`.
 fn packed_files(d: &Path) -> Vec<PathBuf> {
     let mut out = vec![];
     for sub in [d.to_path_buf(), d.join("traces")] {
         for e in std::fs::read_dir(&sub).unwrap() {
             let p = e.unwrap().path();
-            if p.extension().is_some_and(|x| x == "idx" || x == "pos") {
+            if p.extension().is_some_and(|x| x == "idx" || x == "pos" || x == "term" || x == "fast") {
                 out.push(p);
             }
         }
@@ -428,7 +428,7 @@ fn a_store_of_schema_13_is_refused_and_not_changed() -> Result<()> {
     for read_only in [true, false] {
         let r = Store::open(&plain, Options { read_only, ..opts() }).and_then(|st| answers(&st, 300));
         let e = r.err().unwrap_or_else(|| panic!("a store with plain postings files opened and answered (read_only {read_only})"));
-        assert!(e.to_string().contains("packed index file") && (e.to_string().contains(".idx") || e.to_string().contains(".pos")), "{e}");
+        assert!(e.to_string().contains("packed index file") && [".idx", ".pos", ".term", ".fast"].iter().any(|x| e.to_string().contains(x)), "{e}");
     }
     std::fs::remove_dir_all(&plain)?;
     // Schema 13.
```
