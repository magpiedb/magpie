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

**Some numbers "before" change from run to run:** each row with "documents in 4 segments", the 40 runs of 1 MB, `map_spans`
and the diff. Four threads deal the documents out. The numbers "after" were the same in two runs, before and after
the merge of `claude/pack-int`.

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

## Report

The report is of gate 4, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 4 DONE 822b4f6b

That is the last commit of code. The commits after it change pages and result files only.

**The base is `claude/pack-int` (`0c8107fc`).** It was not ready after 2 hours, so the work began on `claude/pack-gate3`
(`fee30b08`). `claude/pack-int` was merged in when it came (`822b4f6b`), and the four modes ran after that merge.

### The goals

| goal | result |
|---|---|
| A trace opens each of its frames once | Yes, in the five traces of the test. The order gives it, for any size of a trace |
| A page of 50 opens at most one frame for each row, and none twice | Yes. With copies of spans: see below |
| The kept frames have a fixed bound | Yes: 4 MiB a call, 32 MiB an export, or one larger frame alone. Tested with an allocator |
| The answers do not change | Yes: every reader of gate 3 against the control, and pages with cursors over packed and live spans |

**The one page that can open a frame twice:** a page with copies of spans. The copy order reads whole texts first,
and the previews come after it. When the frames of these copies are over 4 MiB, a frame can go in between.

**How often** (measured by the review, `review/pack-gate4.md`): a page of 50 over two runs of 240 spans of 60 KB, each
written twice into two packs, unpacked 47 frames. 8 were different.

### Limits that the review found

No answer is wrong in any of them: they cost work, or a count is missing. Findings of `review/pack-gate4.md`.

- **1.** The copy order of a page reads in the order of the page, not of the frames: see above.
- **2.** `diff_traces` with copies opens every frame twice: once for the copy order, once for the steps (120 frames
  opened, 60 different).
- **3.** With one copy live and one packed, `map_spans` and the diff sort a span by the place of its first copy only
  (19 opened for 15, 64 for 30).
- **8.** No count for a trace that lies in two packs.
- **9.** No count for a backward chunk of an export over two packs, and none for a diff with copies.
- **11.** A page shows the text of a document with a text AND a row, which `get_span` refuses (rule I4). Only a bug of
  a publish makes one.
- **The bound is for each reader.** An open export keeps up to 32 MiB between two chunks.
- **5, open:** the stop rule of this gate is a time. The page of 50 runs was not timed.

### Does a page of 50 stay under 50 frames and 8 MiB?

- **Frames: yes.** A row is in one frame, and no frame is opened twice.
- **8 MiB: no, not in a normal case.** 50 spans of 50 different runs of 200 KB unpack **10,080,998 bytes**. That is over
  8,388,608.
- **Why that is normal.** `real-swe-smith` has 1.20 GB in 6,026 traces (`docs/FINDINGS.md`): about 200 KB a run. A
  frame holds whole runs, so it holds about one such run.
- **When it happens:** the 50 rows are of 50 runs. For example the newest spans with an error, or many runs at one time.
- **When it does not:** the newest 50 spans of a few runs. The test has 2 to 5 frames, under 0.5 MB.
- **The line** is about 168 KB for each run (8 MiB / 50). Runs of 1,200 KB unpack 62,507,603 bytes for one page.

**This is a count, not a time.** The rule of gate 0 is a time, and this machine cannot say it. A timed run must decide.

### The case for previews in the pack

Not built: the format is not changed.

| | now | with a part of previews |
|---|---|---|
| read for a page of 50, runs of 200 KB | 10,080,998 plain bytes | at most 2 x 200 characters a row: 20,000 characters, and what is packed next to them |
| previews over 200 characters | the frame | the frame, as now |
| format | - | a new part with the SKIP flag (3.13): an old reader passes over it |
| size of a pack | - | not measured. It must be, on the real sets, against the 88x line |

**My advice:** time the page of 50 different runs first (`real-swe-smith`, `real-lmcache`). Add the part only when that
page is over the rule. Another way with no new part is a smaller `Shape::cut`. It makes frames smaller and packs
larger, because each cut run writes its history again. Its size was not measured.

### Tests

`tests/pack_pages.rs`, 15 tests (14 at the report, one after the review), in every build since the format step:

| test | what it holds |
|---|---|
| `a_trace_opens_each_of_its_frames_once` | Traces of 1, 10, 100, 1,000 and 360 spans, and every text |
| `a_page_and_an_export_of_..` (7 tests) | The tables above: frames, rows, plain bytes, and the memory of the thread |
| `an_export_with_more_frames_than_it_keeps` | The order of a chunk, every second one backwards. A page of 100 rows |
| `the_other_lists_open_each_frame_once` | `map_spans`, the diff, the long previews of traces |
| `the_copies_of_a_page_and_its_previews_share_the_kept_frames` | The copy order gives its frames on |
| `the_kept_frames_never_hold_more_than_their_limit` | Random rows, four limits, one frame over the limit |
| `the_reads_of_a_call_keep_4_mib_of_frames` | After the review: the same limit in `map_spans`, `get_trace` and the diff |
| `the_frame_used_longest_ago_goes_first` | Which frame goes |
| `pages_over_packed_and_live_spans_are_those_of_the_control` | 16 seeds, 7,634 pages with cursors, 7,252 of them over stores with both kinds, previews of up to every character, 120 copies, 15 packs that were published between two pages |

### Test counts, in each mode

One machine: a cloud container with 4 CPUs, as root. `--release -- --test-threads=4`, every test file to its end (two
files at a time). Counts, no times.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal | 1,109 | 2 | 60 |
| `--features pieces-off-default` | 1,109 | 2 | 60 |
| `--features test-next-format` | 1,139 | 2 | 60 |
| `--features test-next-format,pieces-off-default` | 1,139 | 2 | 60 |

- **The 2 failures** are the known ones of `tests/upgrade.rs` as root: `a_cleanup_that_fails_does_not_hide_the_cause`
  and `check_only_reads_and_every_command_removes_a_leftover`.
- **Against `claude/pack-int`** (`review/pack-int.md`): the same counts, and 14 tests more in the
  test format. Its one other failure, a race in `tests/mask.rs`, did not come here.
- `cargo check --workspace --all-targets`: no error.

### Packs off changes nothing

`results/pack-gate3/bytes.sh <scratch folder> origin/claude/pack-int`, result in `results/pack-gate4/bytes.txt`: a normal
build writes the bytes of the base.

- 27 of 27 segment files of the span index and both payloads are the same, with pieces on and with pieces off.
- The answers are the same: 2,137,398 bytes (every trace, session and span).
- The files of `traces/` are compared by name and count only. They differ between two runs of one build (gate 3).

### The planted bugs

`python3 results/pack-gate4/plant.py <scratch folder>`. Result: `results/pack-gate4/planted.json`. **26 of 26 caught.**

- **The kept frames (8):** the wrong frame, no limit, room made too late, the wrong frame goes (2), a wrong sum, nothing
  kept, the small limit for an export.
- **The start of a text (5):** no shared part, the wrong row, a character as one byte, a cut character, one too many.
- **Pages, traces, lists (7):** the order of a page, of `get_trace` and of trace previews; swapped, lost and double
  previews; the frames of the copy order.
- **Exports and others (6):** the order of a chunk, always forwards, the small limit, `map_spans`, the diff, `place`.

**The planted bugs ran before `claude/pack-int` was merged in** (commits `bf5bade1` and the one after it). The code of
this gate did not change with the merge.

**Two were not caught in the first run:** the order of a page, and of the long previews of traces. The kept frames hid
both, because all frames had room. Both tests now have more frames than a call keeps.

### Changes outside my files

- `store.rs`: only in `testing`: `pack_unpacked_bytes`, `FRAMES_OPENED`, `read_packed`, `KEPT_FRAMES`.
- `export.rs`: `map_spans`, `SpanReader::place`, `read_rows`, `chunk_of`. `diff.rs`: the order of `diff_run`.
- `store/publish.rs` and `pack/`: no change.

### What is NOT done

- **No time was measured**, and no real data set was read.
- **An export of many large runs at the same time** still opens a frame for nearly each row (the last row of its table).
- **`why`** reads by run, not by place. Each of its threads keeps up to 4 MiB. Its frames were not counted.
- **`find_traces`** with long previews reads a row twice when both texts are of one span. It opens the frame once.
- **Not run:** the server tests, the Node and Python packages, `bench/magpie/run.sh`, the S3 tests.

### What the builder of gate 7 must know

- **Read by place.** Sort your hits with `Texts::place`, or by (pack, row), before you read a text. Then one kept frame
  is enough. Put the answers back in the order of the list by their number.
- **One place for the memory of 8.6.** `packs::Frames` holds every kept frame of a document reader. `Frames::get` makes room
  first, with `Pack::frame_memory`. Reserve there, and give back when a frame goes and when `Frames` is dropped.
- **What is in no account yet:** `Frames` (4 MiB for each call and for each thread of `why`, 32 MiB for each export),
  and the start text and tables of each open pack.
- **Hand frames on** inside one call with `with_frames` and `into_frames`: a search that opened a frame can give it to the
  previews of the same page. Only for one snapshot: a frame is told by pack id and number, not by generation.
- **Previews:** `Texts::row_texts(at, Some(n), ..)` gives both starts from one row, with no document read.
- **Count with** `testing::FRAMES_OPENED`. It is for one thread: a frame that another thread opens is not in it, but it is
  in `testing::pack_counts`.
- **A page of 50 is over 8 MiB** for runs of 200 KB. A text condition finds rows of many runs, so it meets this case often.
