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

## Counts, before and after

`results/pack-gate4/counts.sh <scratch folder>` makes them: `before.txt` (the code of gate 3 with counters) and
`after.txt`, next to the script. Frames unpacked, not times. Made-up text, frames as the product writes them (64 KiB
or a whole run), compression level 3. "KB" of a run: its plain bytes in the pack.

### One trace (`get_trace`)

| spans | frames of the trace | unpacked before | after | plain bytes before | after |
|---|---|---|---|---|---|
| 1 | 1 | 1 | 1 | 68,788 | 68,788 |
| 10 | 1 | 1 | 1 | 68,788 | 68,788 |
| 100 | 1 | 1 | 1 | 68,788 | 68,788 |
| 1,000, one long history | 1 | 1 | 1 | 614,176 | 614,176 |
| 360, no shared text, documents in 4 segments | 7 | 28 | 7 | 28,817,096 | 7,204,274 |

The number "before" of the last row changes from run to run (28 here): four threads deal the documents out.

### A page of the 50 newest spans with previews

| store | packs | frames before | after | rows read before | after | plain bytes, before and after |
|---|---|---|---|---|---|---|
| 400 runs of 30 KB, one after the other | 1 | 3 | 3 | 100 | 50 | 218,166 |
| the same | 20 | 5 | 5 | 100 | 50 | 311,854 |
| 400 runs of 30 KB at the same time | 1 | 18 | 18 | 100 | 50 | 1,621,445 |
| the same | 20 | 30 | 30 | 100 | 50 | 2,182,600 |
| 60 runs of 150 KB at the same time | 20 | 50 | 50 | 100 | 50 | 7,642,189 |
| 60 runs of 200 KB at the same time | 20 | 50 | 50 | 100 | 50 | **10,080,998** |
| 52 runs of 1,200 KB at the same time | 4 | 50 | 50 | 100 | 50 | **62,507,603** |

- **A simple page did not need fewer frames.** The code of gate 3 already opened each once here, because these
  documents lie in the order of the rows. What is new for it: half the rows read, and only the start of each text built.
- Previews of 200 and of 1,000 characters unpack the same frames.

Two pages where the order and the kept frames count:

| page | frames before | after | plain bytes before | after |
|---|---|---|---|---|
| 50 rows, each span written twice (two packs) | 72 | 20 | 5,044,961 | 1,401,353 |
| 100 rows of 40 runs of 1 MB, documents in 4 segments | 89 | 40 | 89,256,176 | 40,115,267 |

### An export of a whole store

| store | packs | frames of the store | unpacked before | after | plain bytes before | after |
|---|---|---|---|---|---|---|
| 400 runs of 30 KB, one after the other | 1 | 134 | 134 | 134 | 12,472,726 | 12,472,726 |
| the same | 20 | 140 | 425 | 140 | 38,415,629 | 12,472,599 |
| 400 runs of 30 KB at the same time | 1 | 134 | 1,422 | 134 | 132,392,581 | 12,472,194 |
| the same | 20 | 140 | 1,781 | 140 | 158,998,968 | 12,473,012 |
| 60 runs of 150 KB at the same time | 20 | 60 | 1,113 | 60 | 170,110,447 | 9,170,360 |
| 60 runs of 200 KB at the same time | 20 | 60 | 1,215 | 60 | 244,971,153 | 12,097,336 |
| 40 runs of 1 MB at the same time, 250 spans each | 1 | 40 | 5,653 | 360 | 5,669,273,870 | 361,039,887 |
| 52 runs of 1,200 KB at the same time, 8 spans each | 4 | 52 | 434 | 428 | 542,566,024 | 535,065,115 |

**The last row is not solved.** Its frames (62 MB) are more than an export keeps, and a chunk has only a few of its
large rows. So nearly each row opens its frame again. The rows of that store are large too: up to about 1 MB of text each.

### The other lists

| read | different frames | unpacked before | after |
|---|---|---|---|
| `trace_spans` for MCP (`map_spans`), 200 spans | 6 | 24 | 6 |
| `diff_traces`, two runs of 200 spans | 12 | 48 | 12 |
| `find_traces`, 100 traces, 200 characters | 0 | 0 | 0 |
| `find_traces`, 100 traces, 1,000 characters | 60 | 100 | 60 |
