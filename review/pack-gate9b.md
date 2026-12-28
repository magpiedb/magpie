REVIEW IN WORK

# Review of gate 9b of the tight pack (ANU-157): packs of a store in a bucket

Reviewed: `git diff origin/claude/pack-base3 origin/claude/pack-gate9b` (15515fa9). No product code changed.

## Part 1: the diff is read (notes, not yet findings)

- `packs::is_name`: read. Only `packs/<u64>-<u32>-<16 small hex>.pack` passes; the numbers must print as they were written.
- `writer::names`, `Up::upload`: the files go up before the manifest, from handles of the commit hook.
- `sync.rs`: a download checks the length only; `packs/` is swept by name.
- `reader.rs`: the cache key holds the object key (writer id, generation, random part).
- Open questions that the runs of part 2 must answer are in work.
