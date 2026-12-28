# The tight pack, gate 4: pages (ANU-157)

Read `pack-design.md` first: sections 3.5, 7 and 13. Then `agent-pack-docs.md` (gate 3).
This page has the plan of gate 4, its counts, its decisions, and at its end the report.

A text of a packed span lies in a FRAME: one packed block with the rows of some whole runs. To read one row, the
whole frame is unpacked. So the work of a read is the number of frames that it unpacks, and their plain bytes.

## The problem

- A reader kept one frame (`Kept` in `packs.rs`).
- It asked for the rows in the order of the documents. The rows of a pack stand in the order of the runs.
- So a frame was unpacked, dropped, and unpacked again for a later row.

## What gate 4 does

| what | where |
|---|---|
| **An order.** The live spans first, in the order of the doc store, as before. Then the packed ones, by pack and row | `owners.rs` (`Texts::place`) |
| **Kept frames.** A reader keeps frames up to a limit in bytes. The one used longest ago goes first, before the next one is read | `packs.rs` (`Frames`) |
| **A page** reads each packed row once for both previews, and does not read its stored document | `query.rs` (`search_query`) |
| **A preview** builds only the first characters of the input, not the whole input | `packs.rs` (`input_start`, `text_start`) |
| **The copy order** of a page gives its frames to the previews | `query.rs` (`TopByTime::finish`) |
| **An export** reads the packed rows of every second chunk backwards | `export.rs` (`chunk_of`) |

The order is used by `get_trace`, `search_query`, the long previews of `find_traces`, `trace_spans` for MCP
(`map_spans`), `diff_traces` and `export`.

**Why backwards.** Neighbour chunks of an export have rows of the same frames. When these are more than the reader
keeps, the same order each time finds none of them: the oldest frame goes right before it is asked for. Backwards, a
chunk begins with the frames that the chunk before it ended with.

## The limit of the kept frames

| reader | limit | constant |
|---|---|---|
| a call: a page, `get_trace`, `get_span`, a diff, one thread of `why` | 4 MiB | `CALL_FRAMES` |
| an export | 32 MiB | `EXPORT_FRAMES` |

- **What counts:** the plain bytes of a frame and 24 bytes for each row. For the frame that is being read, its packed
  bytes too (`Pack::frame_memory`).
- **The bound:** the limit, or one frame alone when that frame is larger than the limit. A frame has at most 4 MiB
  of plain bytes (3.10).
- **Not in it:** the start text and the tables of an open pack (8.6, gate 7), the texts of the answer, the context
  of zstd.
- **The test:** `the_kept_frames_never_hold_more_than_their_limit`, with an allocator that counts.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-4-1 | How much does a reader keep? | 4 MiB a call, 32 MiB an export | With the order, a call needs one frame. The rest is for copies and for `why`. An export has the runs of one time open |
| D-pack-4-2 | One account for the process? | No: a limit for each reader | Section 8.6 is gate 7. `Frames` is one place, so an account can go in there |
| D-pack-4-3 | Live and packed rows of one page | Live first, as before; packed after them | A store with no pack reads in the order of before |
| D-pack-4-4 | Does a page read the stored document of a packed span? | No | It has no text. The numbers are columns. See "What a page no longer sees" |
| D-pack-4-5 | An export with more frames at one time than it keeps | Every second chunk goes backwards | 4,183 frames became 360 in the test. No more memory |
| D-pack-4-6 | Previews in the pack | Not built. The format is not changed | The case and its counts are in the report |

**What a page no longer sees.** A document with a text AND a row breaks rule I4. `get_span`, `get_trace` and the
export still refuse it. A page of previews now shows the text of the pack. `testing::pack_rule` finds such a document.
