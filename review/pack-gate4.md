VERDICT: GO ON

# Review of pack gate 4: pages (`claude/pack-gate4`, `8be60aa`)

Base: `origin/claude/pack-int`. The diff: `crates/core/src/{packs,owners,query,export,diff,store}.rs`,
`tests/pack_pages.rs`, `docs/agent-pack-pages.md`. This review changes no product file.

Machine: a cloud container, 4 CPUs, Linux, as root. Release builds with `--features test-next-format`. No timed
run was made. All texts of the tests are made up.

The tests of the review: `review/pack-gate4-tests.patch` (a new file `crates/core/tests/review_gate4.rs`). Run:
`cargo test --release -p magpiedb --features test-next-format --test review_gate4 -- --test-threads=1 --nocapture`.

## The findings

No MUST FIX. No wrong answer, no lost data, no panic and no hang was found.

| # | weight | what | where |
|---|---|---|---|
| 5 | SHOULD | The stop rule of the gate is a time, and no time exists. The stated miss (10,080,998 bytes) is right | design 7.3, 13 |
| 6 | SHOULD | No test asks a preview of a packed span over 1,000 characters: a planted wrong answer passes | `query.rs:945` |
| 7 | SHOULD | The bound of 4 MiB is not tested for `get_trace`, `map_spans`, the diff | `owners.rs:196` |
| 10 | SHOULD | The report is not finished: five counts are placeholders | `agent-pack-pages.md:130-211` |
| 1 | SHOULD (report), LATER (code) | A page with copies in two packs: 47 frames opened, 8 different | `query.rs:3067` |
| 2 | LATER | `diff_traces` with copies opens every frame twice | `query.rs:2663` |
| 3 | LATER | One copy live, one packed: `map_spans` and the diff read in document order | `export.rs:295`, `diff.rs:437` |
| 8, 9 | LATER | No count for a trace in two packs, a backward chunk of two packs, a diff with copies | part 6 |
| 11 | LATER | A page no longer refuses a document that breaks rule I4 | `query.rs:933` |

Why GO ON: the code gives the answers of the control in every case that was tried, and its bounds hold. The
SHOULD list is tests, the report and one timed run. None of them changes a reader.

**Before gate 7 builds on this:** the timed run of finding 5. Design says that a page over the rule stops the work
after the gate.

## Part 1: wrong answers

**No wrong answer found.** The 14 tests of `tests/pack_pages.rs` pass here (`14 passed; 0 failed`).

The test `hard_texts_are_those_of_the_control` of the review compares a store with packs to its control:

- **Texts:** characters of 2, 3 and 4 bytes with no space, empty inputs and outputs, shared histories, one input of 3 MB.
- **Writes:** a packed trace that is deleted, a packed span that is replaced, a live copy of a packed span.
- **Reads:** pages with cursors (limits 1 to 1,000; 0 to `usize::MAX` characters), `find_traces`, `get_trace`,
  `trace_spans`, `get_span`, the export, a diff.

Output: `REVIEW hard texts: 3420 pages the same as the control; frames unpacked 4124, different 6`.

Read, and right:

- `diff.rs:445-472`: the new order cannot change a diff. The second loop reads in start order each step that the
  budget left out.
- `export.rs:745`: `!pack, !row` turns only the order of the reads. The lines go out by row number (`read_rows`).
- `packs.rs:214-229` (`input_start`): `format.rs:914` refuses a row that keeps more than its earlier row has, so
  no slice is out of range.
- `packs.rs:232-240` (`text_start`): 4 bytes for each character always hold the first `n` characters.

## Part 2: the bounds, frames opened twice, the stated miss

### Finding 1. LATER (the code), SHOULD (the report): a page with copies opens frames many times

`query.rs:3067-3072` (`TopByTime::finish`). The report says a frame "can go in between". Measured: 47 opened, 8 different.

1. Two runs of 240 spans of 60 KB are written twice with `write` (same ids, same starts). Each time they are packed: two packs.
2. `search_query`, limit 50, 200 characters.
3. `finish` reads both copies of each row whole, in the order of the page. Four frames of 1 MB take turns. With
   the packed bytes of the next one they are over 4 MiB.

Proof (`copies_in_two_packs`):

```
REVIEW copies how=1: page of 50: frames unpacked 47, different 8, plain bytes 40747704  <-- A FRAME TWICE
REVIEW copies how=1: page of 100 of one trace: frames unpacked 15, different 8, plain bytes 11702220  <-- A FRAME TWICE
```

The test of the gate (`the_copies_of_a_page_..`) has runs of 20 KB: all its frames have room. A span is there twice
only after two `write` calls with one id and one start, so the code is LATER. The report must say the measured size.

### Finding 2. LATER: copies are not the only case of the page. `diff_traces` opens every frame twice

`query.rs:2663` (`count_and_page`) and `diff.rs:432`. The report names only the page.

1. The same store as finding 1. `diff_traces` of the two runs.
2. `count_and_page` calls `finish`: it reads every copy whole for the copy order, with frames of its own
   (`&mut Frames::new(CALL_FRAMES)`), and drops them.
3. `diff_run` reads every step again with a new `SpanReader`.

Proof:

```
REVIEW copies how=1: diff_traces: frames unpacked 120, different 60, plain bytes 115221720  <-- A FRAME TWICE
```

Without copies the diff opens each frame once (`the_other_lists_open_each_frame_once` passes).

### Finding 3. LATER: one copy live and one packed: `map_spans` and the diff read in the order of the documents

`export.rs:295` and `diff.rs:437`: the order is `place(places[i][0])`, the place of the FIRST copy only.

1. Two runs are written and packed. The same spans are written again and stay live.
2. For a span whose first place is the live copy, `place` gives `None`: it is sorted by its document.
3. Its packed copy is then read in the order of the documents, not of the rows.

Proof (`one_copy_packed_one_live`; 480 of 960 documents packed):

```
REVIEW copies how=2: map_spans: frames unpacked 19, different 15, plain bytes 18483483  <-- A FRAME TWICE
REVIEW copies how=2: diff_traces: frames unpacked 64, different 30, plain bytes 61691628  <-- A FRAME TWICE
```

`get_trace`, `trace_spans`, the pages and the export of that store opened each frame once.

### Finding 4. The kept frames stay in their bound

No fault found. `packs.rs:194-199` makes room before the read, with `frame_memory` (packed and plain bytes, 24
bytes a row). `Unpacked::memory` is never more: `format.rs:359` reserves the exact plain bytes, `format.rs:906` at
most the rows.

Measured by the test of the gate, with a frame of 4,469,679 bytes in the pack:

```
limit 0: held 6316730 at most, 1157 frames unpacked, 56 different, largest 4469679
limit 4194304: held 6317798 at most, 977 frames unpacked, 56 different, largest 4469679
```

**What the bound is not** (LATER, for gate 7): it is for each reader. An open `Export` keeps up to 32 MiB between
two chunks for as long as its caller holds it; before this gate it kept one frame. Each thread of `why` keeps 4 MiB.

Design 7.2 asks for "the memory of 8.6": no account yet (D-pack-4-2 says so).

### Finding 5. SHOULD: the stated miss is right, and the stop rule of the gate is not yet decided

The number is right. This run printed it again:

```
| page of 50, Newest, 200 characters: 60 runs of 200 KB at the same time, 20 packs | 50 | 50 | 50 | 10080998 |
```

- 10,080,998 > 8,388,608. These are bytes UNPACKED by the page. The page HELD at most 4 MiB and 2 MiB at once
  (`pack_pages.rs:275` passes).
- "8 MiB" is not in `pack-design.md`. Its rule for gate 4 (section 13) is a TIME: "a page over the rule of gate 0:
  then previews as a new part first".
- The rule of gate 0 for the newest 50: a median over 50 ms, a worst over 250 ms, or over 10 ms and more than 10 ms
  slower than the live store.

**What design says must happen:** section 7.3: "Gate 4 measures the page. If it is over the stop rule (gate 0),
previews come as a new part with the SKIP flag."

So the main session must time a page of 50 spans of 50 runs
(`real-swe-smith`) on a quiet machine. Until then gate 4 has no result for its stop rule.

The advice of the builder (time first, then decide) is what design says. A page of runs of 1,200 KB unpacks
62,507,603 bytes: that case will not pass a time rule without the new part.

## Part 3: errors

**No fault found.** The tests of gate 3 run the new readers on a damaged and on a lost pack. On this code:
`tests/pack_docs.rs`: `15 passed; 0 failed`, with `a_damaged_pack_file_is_an_error_of_the_read_and_never_a_text`,
`a_lost_pack_file_stops_the_open_with_its_name` and `a_pack_file_of_another_length_stops_the_open`.

- The damaged-file test reads pages of 80 characters (the new `row_texts`), trace previews of 500, `get_trace`,
  `get_span` and the export: the right text, or an error that names the file.
- `packs.rs:199`: a frame that does not unpack is an error before anything is kept. `held` and `used` are not changed.
- `input_start` and `text_start` end: each step goes to an earlier row (`format.rs:915`).

Not tested by anybody: a pack file that gets shorter WHILE a store has it open. The read is `Handle::read`, an I/O
error by reading the code. LATER.

## Part 4: the feature off, and the feature on with no pack

**No fault found.** By reading, each changed path does the work of before:

| path | with no pack |
|---|---|
| `owners.rs:226` (`packed`) | feature off: `fs.pk` is `None`, the first line returns. Feature on: one look in a map; the columns of a segment were asked once before too (`start`, `whole`) |
| `query.rs:933` (page) | `packed` is `None`: the same document read, in the same order |
| `query.rs:993` (`get_trace`) | the key is `(None, i)`: the order of before |
| `query.rs:2514-2519` (`stored_texts`) | the key is `((None, i), i)`: the order of before |
| `export.rs:295`, `diff.rs:437` | the key is `(None, first place)`: the order of before |
| `export.rs:739-748` (chunk) | the key is `(None, (slot, doc))`: the order of before. A score asks nothing |
| `Frames::new` | an empty map and tree: no memory |

Run here, the whole test suite of `magpiedb` with NO feature (`cargo test --release -p magpiedb --no-fail-fast --
--test-threads=2`): **1,109 passed, 2 failed, 60 ignored.** The 2 are the known ones of `tests/upgrade.rs` as root
(`crates/core/AGENTS.md`). Tests that count the reads of documents are in that suite (`tests/pieces.rs`, `tests/real_reads.rs`).

Feature on, no pack: the controls of `pack_pages.rs`, of `pack_docs.rs` and of the review are such stores, and
`a_store_with_no_pack_has_no_new_file_and_no_new_byte_in_its_payload` passes.

**Not done:** the same reads on a build of `claude/pack-int`, byte against byte. No time was measured.

### Finding 10. SHOULD: the report of the builder is not finished

`agent-pack-pages.md:130-211`. It says "GATE 4 PARTLY". Five places hold a placeholder and no number:
`@NORMAL@`, `@OFF@`, `@NEXTOFF@`, `@CHECK@`, and `@BYTES@`, the whole section "Packs off changes nothing".

Rule 1 of `AGENTS.md`: no claim without proof. This review gives the normal count (above). Still owed:
`pieces-off-default`, both features, `cargo check --workspace --all-targets`, the server tests.

### Finding 11. LATER: a page shows a text that `get_span` refuses

`query.rs:933-936` (D-pack-4-4). A page no longer reads the document of a packed span, so it does not see a
document with a text AND a row (rule I4). Before the gate the page was an error (`owners.rs:257`).

Only a bug of a publish makes such a document, and `testing::pack_rule` finds it. The owner should know that one
refusal is gone.

## Part 5: readers next to a publish or a merge

**No fault found.** Every reader takes the searcher and the packs in one call (`self.spans()`), and the kept frames
never leave that call or that `Export`. A frame is told by pack id and number only: right for one snapshot.

The test `readers_next_to_publishes` of the review: two threads read pages with cursors (200 and 700 characters),
`get_trace`, an export, `map_spans` and trace previews of 900 characters, while the writer packs 40 traces one by
one with a commit after each.

```
REVIEW race: 450 rounds of 6 reads next to 40 publishes, all as the control; packed documents 320 of 320
```

Limit: the publish is the test-only one of gate 3 (no job, no traffic). The real job is gate 5.

## Part 6: planted bugs

`review/pack-gate4-plant.py` plants one bug at a time in a scratch worktree, and runs `tests/pack_pages.rs`. When
no test fails, it runs `pack_docs`, `pack_rule` and the tests of the review. Result: `review/pack-gate4-planted.json`.
None is a copy of the 26 bugs of the builder. Before the first bug every test passed.

| bug | where | tests of the gate |
|---|---|---|
| R1 a use of a kept frame leaves its old place in the list of uses | `packs.rs:191` | CAUGHT (2 tests) |
| R2 a call keeps 64 MiB of frames, not 4 MiB | `packs.rs:158` | CAUGHT (1) |
| R3 a `Texts` with no frames of its own has no limit | `owners.rs:196` | **NOT CAUGHT** |
| R4 the start of an output is taken for the whole output | `packs.rs:326` | CAUGHT (10) |
| R5 a backward chunk of an export turns the rows, not the packs | `export.rs:745` | **NOT CAUGHT** |
| R6 the diff orders its steps by the place of the last copy | `diff.rs:437` | **NOT CAUGHT** |
| R7 `Texts::start` gives 1 character when 0 are asked | `owners.rs:389` | not caught; no gap (below) |
| R8 `get_trace` orders its packed spans by row, not by pack | `query.rs:993` | **NOT CAUGHT** |
| R9 a preview of a packed span of a page has at most 1,000 characters | `query.rs:945` | **NOT CAUGHT** |
| R10 the start of an input is taken for the whole input | `packs.rs:325` | CAUGHT (10) |

R7 is no gap: no caller asks `Texts::start` for 0 characters of a packed span (a page uses `row_texts`, a trace
list of up to 200 characters reads its summary).

### Finding 6. SHOULD: no test has a preview of a packed span over 1,000 characters (R9: a wrong answer)

`query.rs:945`. With `Some(n.min(1000))` a page gives 1,000 characters where 5,000 were asked. `pack_pages` (14
tests), `pack_docs` (15) and `pack_rule` (1) pass. The largest `preview_chars` there is 1,000 (`pack_pages.rs:544`,
`pack_docs.rs:218`).

Only the test of the review fails: `hard_texts_are_those_of_the_control` (it asks `3 << 20` and `usize::MAX`).
Add such sizes to the list of `pages_over_packed_and_live_spans_are_those_of_the_control`.

### Finding 7. SHOULD: the bound "4 MiB a call" is tested for a page and an export only (R3)

`owners.rs:196`. With `Frames::new(usize::MAX)` there, `get_trace`, `map_spans`, `get_span`, the diff, the trace
previews and each thread of `why` keep every frame. No test fails.

The allocator of `pack_pages.rs` measures `search_query` and `export` (`:268`, `:281`), which bring frames of
their own, and `read_packed` with a limit of its own. Add `peak(..)` around `get_trace` of the trace of 7 frames
(`:214`, 7.2 MB) and around `map_spans`.

### Finding 8. LATER: a trace in two packs has no count (R8)

`query.rs:993`. Every trace of `a_trace_opens_each_of_its_frames_once` is in one pack, so the pack number of the
order is not tested. A trace is in two packs when it got spans after its first pack. That is the normal case of
gate 5, so the test belongs there at the latest.

### Finding 9. LATER: the backward order of two packs, and the order with copies, have no count (R5, R6)

`export.rs:745`, `diff.rs:437`. `an_export_with_more_frames_than_it_keeps` has one pack; the diff test has no
copies. Both bugs cost work only, never an answer. R6 is the untested side of finding 3.
