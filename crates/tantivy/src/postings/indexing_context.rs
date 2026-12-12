use stacker::MemoryArena;

use crate::indexer::path_to_unordered_id::PathToUnorderedId;
use crate::postings::term_table::{Batch, TermTable};

/// IndexingContext contains all of the transient memory arenas
/// required for building the inverted index.
pub(crate) struct IndexingContext {
    /// The term index is an adhoc hashmap,
    /// itself backed by a dedicated memory arena.
    pub term_index: TermTable,
    /// The words that wait for their place in `term_index` (a change of Magpie). Empty between two texts.
    pub batch: Batch,
    /// Arena is a memory arena that stores posting lists / term frequencies / positions.
    pub arena: MemoryArena,
    pub path_to_unordered_id: PathToUnorderedId,
}

impl IndexingContext {
    /// Create a new IndexingContext given the size of the term hash map.
    pub(crate) fn new(table_size: usize) -> IndexingContext {
        let term_index = TermTable::with_capacity(table_size);
        IndexingContext {
            arena: MemoryArena::default(),
            term_index,
            batch: Batch::default(),
            path_to_unordered_id: PathToUnorderedId::default(),
        }
    }

    /// Returns the memory usage for the inverted index memory arenas, in bytes.
    pub(crate) fn mem_usage(&self) -> usize {
        self.term_index.mem_usage() + self.arena.mem_usage()
    }
}
