//! What the changes of Magpie did (CHANGES-FROM-TANTIVY.md): for tests and benches, so that a test can say that the new
//! way ran.

use std::sync::atomic::AtomicU64;

/// The counts of this process.
pub static COUNTS: Counts = Counts {
    merged_positions: AtomicU64::new(0),
    copied_positions: AtomicU64::new(0),
};

/// See [`COUNTS`].
pub struct Counts {
    /// Positions of segments with no deletes that a merge wrote.
    pub merged_positions: AtomicU64,
    /// Those of them whose packed blocks were copied as they are.
    pub copied_positions: AtomicU64,
}
