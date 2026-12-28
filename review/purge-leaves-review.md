REVIEW IN WORK

# Review of the purge repair (ANU-159)

## Notes, part 1: the reading

- A merge loses also at a COMMIT that empties one of its segments (`SegmentManager::remove_empty_segments`). The words "the purge started every merge that can make one" are not true. The code is right for it.
- The wait looks at every lost merge of the store, not only at those of this purge.
- `settle` does not look at `failed_to_delete_files`: a file that cannot be removed is only logged.
- Next to a writer at full speed a purge takes seconds, with and without the repair (it waits behind the queue).
- 200 kills in the middle of a purge: every accepted write was there.
- A save of `meta.json` that fails at the end of a merge: the garbage collection runs now, before it did not. The active meta of the updater holds the old segments. Test: `crates/tantivy/tests/review_lost_merge.rs`.
