VERDICT: (open, the review is running)

# Review of gate 6b: search in a store with packs

Under review: `origin/claude/pack-gate6b` (`3435c178`) against `origin/claude/pack-int`.

## Part 1: the diff, path by path

Read whole: every changed line of `src/`, `packs/ask.rs`, `pack/search.rs`. "Once" = a packed span and a live span are each counted once.

| path | packs of the same commit | once | dead rows | note |
|---|---|---|---|---|
| `query.rs` `count`, `search_query`, `trace_match` | yes, `spans()` / `all()` | yes | yes | |
| `group.rs` | yes | yes | yes | the saved sums take `kind` and `model` only |
| `steps.rs` | yes | yes | yes | the filter of a step is built and asked two times |
| `export.rs` | yes, the snapshot is now taken first | yes | yes | |
| `score_agg.rs`, `contracts.rs` | yes | yes | yes | |
| `why.rs` groups | yes | yes | yes | |
| `why.rs` recount | says that it cannot count | | | D-pack-6b-5 |
| `scan_stream.rs` | a test door only | | | |
| `query/trace_numbers.rs` | yes, for the life of the reader | yes | yes | |
| `store/delete.rs`, at the call and at its turn | yes | yes | yes | a replay lifts the word limit for conditions on facts too |

- **Once:** `Unpacked` cuts the live part to documents with no `pk_row`. `PackRows` gives only documents with it.
- **A publish:** searcher and packs change under one lock (`Store::all`). `PackWeight::docs` refuses another snapshot.
- **A trace half in a pack:** both halves are documents of one index, so a list joins them by the trace number.
- **Other readers of text words:** a search for `fs.input`, `fs.output`, `fs.w` found only `why_phrase`, which is off with packs.
