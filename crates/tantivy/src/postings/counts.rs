//! What the changes of Magpie did (CHANGES-FROM-TANTIVY.md): for tests and benches, so that a test can say that the new
//! way ran.

use std::sync::atomic::AtomicU64;

/// The counts of this process.
pub static COUNTS: Counts = Counts {
    merged_positions: AtomicU64::new(0),
    copied_positions: AtomicU64::new(0),
    linked_docs: AtomicU64::new(0),
    linked_bytes: AtomicU64::new(0),
    loaded_segments: AtomicU64::new(0),
    whole_metas: AtomicU64::new(0),
};

/// See [`COUNTS`].
pub struct Counts {
    /// Positions of segments with no deletes that a merge wrote.
    pub merged_positions: AtomicU64,
    /// Those of them whose packed blocks were copied as they are.
    pub copied_positions: AtomicU64,
    /// Texts that start with the text of an earlier document (repeats.rs).
    pub linked_docs: AtomicU64,
    /// The bytes of them that were not read again.
    pub linked_bytes: AtomicU64,
    /// Segments that an `IndexReader` opened, at its start and in its reloads.
    pub loaded_segments: AtomicU64,
    /// Reads of a `meta.json` that made all of it, the schema too (index_meta.rs).
    pub whole_metas: AtomicU64,
}
