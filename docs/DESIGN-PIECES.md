# Design: keep a repeated piece of text once, in the real store (ANU-72). Version 5, for build step 3

**Status: DESIGN of build step 3 (pointers). Gates 1 and 2 are being built by another agent. Nothing of gates 3a to 6 is built.** Date: 2026-12-01. Base: `main` at `5220396`. One machine.

| Step | What | Status |
|---|---|---|
| Build step 1 | The file format of schema 10, with nothing in it | **In the store** (F56, D80 to D82) |
| Build step 2 | The cut, every piece own, behind the test switch `testing::CUT_TEXTS` | **In the store**, timed (F58, D84 to D88) |
| Bench steps 1e, 1f | Stitches; one stitch for the first seam; small repeats stay own | **Measured and timed in the bench** (F57, F59, D83, D89) |
| Build step 3 | Pointers: this document | DESIGN; gates 1 and 2 may be built |

**The old texts** are in git. Version 4: `git show 5220396:docs/DESIGN-PIECES.md`. Version 3: `git show 4671f4f:docs/DESIGN-PIECES.md`.

**Why version 5.** A second model reviewed version 4, with scratch tests. All 12 items of the first review are closed in the design, three with a condition. Gates 1 and 2 may be built. Gates 3 and 4 were blocked by seven new findings. The main session of the project then gave ten points of direction (2026-12-01). The largest: do not hold every write; give each document to the index when the writer takes it, in the order of the queue, as today; a hard case marks its trace and hour dirty, and the rebuild at the ordinary commit reads the pending spans back from the write log.

**For the agent that builds gates 1 and 2: section 2 and the gates 1 and 2 of section 13 are the text of version 4, and what they build did not change.** One sentence of 2.1 has other words (why there is no `s_in` column).

A number here is **measured** (a file in `results/` or a FINDINGS section is next to it), **run** (a scratch test of this document, section 17), an **estimate** (the method is next to it), or **OPEN**. Every claim about the code names the file and the function that was read.

## The findings of the second review, and what version 5 does

| # | Finding | What version 5 does | The test that proves it (section 12) |
|---|---|---|---|
| N1 | Writing the held writes hour by hour can delete a pending document that must stay | **No held writes, no pass by hour.** Each document goes to the index when the writer takes it, with today's delete of an `upsert` in today's place (3.2). A rebuild deletes its trace and hour at the commit and then adds the final documents of that hour; what is final comes from the facts of the WHOLE trace (3.7) | `upsert_then_write_in_two_hours`: both orders, with and without a dirty hour; the documents, the sums, the session rows; after the commit, a replay and a purge |
| N2 | A short phrase misses a stitch in a segment that owns no piece | The source segments of a stitch are chosen by their owned OR pointer ranges, as `one.rs` does (6.3) | `a_stitch_in_a_segment_that_owns_nothing`: three segments; then with old versions deleted, after a merge, and with the fallback forced |
| N3 | The memory bound of the held writes is false | Nothing is held. The memory model is today's; what version 5 adds is listed with its bound (3.10, section 11) | `error_heavy_batches`, `one_oversized_batch_and_a_rebuild`, `a_replay_with_a_rebuild`: counts of the writer, not a footprint |
| N4 | "At most two rebuilds" has no end | A PLAIN hour proves every check: the ordinary replacement of today, also for a span id with two live copies. Two copies are no hard case by themselves (3.7) | `plain_is_the_end`: many cycles of a second `write` and an `upsert`; the count of rebuilds stops |
| N5 | Writing by trace and hour undoes the time order of an import | Documents go to the index in the order of the queue. Only a rebuilt hour is written at the commit (3.2, 3.7) | Gate 3a: `magpie-scale segments` after an import: "segments that cover one moment" stays 1.0; the same count with forced rebuilds |
| N6 | "Each document is read once" in a rebuild is not supported | A resolver of owners for one trace and hour: one pass over the columns, a cache of piece bytes with a byte limit, and three counts (5.1) | `a_trace_of_100000_spans_work_count`, in gate 3a (no owner) and in gate 3b (owners outside a small cache) |
| N7 | The reader budget has no rule for state that a running query holds; "scan Y" does not answer for X | Bytes are reserved before they are made, and counted until the last query lets go. Over the budget the target segment X is scanned, never Y (6.7) | `two_searches_under_one_budget`, `a_source_segment_over_the_budget` |
| 7 | (condition) allocations held by active queries | As N7 | As N7 |
| c | (condition) "so every byte is equal" in 3.6 | "Equal by the hash", with the chance (3.3, 3.6) | `an_equal_hash_is_not_an_equal_piece`, with a case for the hash of a text |
| d | (condition) a run has 56 bits for its first number | A guard: no text is cut when the counter would pass 2^56 (3.5) | `piece_numbers_at_the_56_bit_limit` |

## The direction for version 5, checked against the code

| # | Direction | Does it hold? |
|---|---|---|
| 1 | Do not hold every write. Give documents to the index in queue order, as today | **Holds** (3.2). **Run**: on the store of today, `upsert(s, hour 1)` then `write(s, hour 0)` leaves two documents, and the other order one. One detail in its place: a write to an hour that is ALREADY dirty is not given to the index (the rebuild adds it); else it would be indexed two times |
| 2 | A hard case marks its trace and hour dirty; the rebuild at the commit reads the pending spans back from the write log by reference, or from a spool file | **Holds, with two things to know** (3.8). (a) A log record is one whole batch (`wal.rs`, `Op::Spans`), so a reference must name one SPAN inside it: the file, the byte range of the span, a checksum: 24 bytes. (b) With `Durability::None` there is no record today (`Store::record`), and `magpie-server import` has that as its default (`crates/server/src/main.rs`). The spool then costs each write a JSON coding and a file write: to measure in gate 3a |
| 3 | Finding 1: the plan covers the whole trace | Holds: the facts of a trace already are that plan (3.7) |
| 4 | Finding 2: owned OR pointer ranges | Holds. The other places that choose by owned numbers are right as they are (6.3) |
| 5 | Finding 4: a PLAIN hour uses the ordinary replacement, also for two copies | Holds, and more: with a document given to the index at once, each copy has its own facts, so two copies need no rule of their own (3.7) |
| 6, 7, 8 | The resolver, the reader budget, the three conditions | Hold (5.1, 6.7, 3.3, 3.5) |
| 9 | "A text that another span points to is never replaced in place: the old owner's document is kept alive only as an owner" | **Does not hold.** A document that is in the span index and is not a span breaks five places that take every document as a span: `AllQuery` and the time range in `Store::build`, `Store::span_count`, `rollup::Taken`, the counts of `drop_inner`; and `delete_trace` deletes by the term `trace_id`. (The same reason ended the "holder" of version 2.) The nearest thing that works: the hour is rebuilt, and the second rebuild makes it PLAIN, so the cost has an end (4.3) |
| 10 | Gate 3 in three parts; the import check and the work count early | Holds (section 13) |

## What cannot work in the real store as the bench has it (kept from version 3)

| # | The bench said | What the code says | What this design does |
|---|---|---|---|
| 1 | "In a segment the piece numbers grow with the document number" (`bench/magpie/src/pieces/one.rs`, `Pass::find`) | A merge puts its segments one after the other in the order of TIME (`crates/core/src/merge.rs`, `CappedMerges::order`; Tantivy 0.27 `src/indexer/merger.rs`, `get_doc_id_from_concatenated_data`). `cluster_by_trace` sorts by trace id. A text that an `upsert` keeps puts old numbers into a new document | The reader checks each segment once; if not in order, it finds an owner among the spans of the trace (6.7) |
| 2 | One stitch, in the first span with the seam; the set of stitched seams is in memory only | An `upsert` can replace that span | Invariant I3; a span that owns the second piece of a seam always has the stitch; the facts of a span name the stitches it made first; a lost stitch that another span needs is a hard case (3.7) |
| 3 | The reader state is made once for the whole index; `Ctx::pointed_owner` depends on other segments (`join.rs`) | A store gets a segment every 500 ms | The state of a segment comes from that segment alone. `pointed_owner` is not built (6.7) |
| 4 | A phrase alone is timed | The bench makes the whole answer of a segment first and holds one lock for a search | Risks 3 and 4 (section 14) |

## Summary

1. A text of 256 bytes or more is cut into pieces of about 1 KB. A new piece stays in its span. A piece that an earlier span of the same trace and hour holds is a pointer. No piece documents. (Kept.)
2. **Three invariants** say what a correct store is: I1 pieces, I2 words, I3 seams (1.5).
3. **Schema 11**: schema 10, plus the stitches (`x_in`, `x_out`) and a stored preview (`pv_in`, `pv_out`). The gap is 64 positions, with a guard for the query and the size limit of today. (Gate 1, as in version 4.)
4. **The writer thread decides for each span when it takes it from the queue, and gives the document to the index at once**, with today's delete of an `upsert` in today's place. The order of the documents and the memory model are today's (3.2).
5. **A hard case is any write after which the three invariants cannot be proved from memory.** It marks its trace and hour dirty. At the ordinary commit a dirty hour is rebuilt: one delete of the trace and hour, then every document of it again, with fresh numbers and a new deduplication (3.7). Not known always means rebuild.
6. **The rebuild reads the pending spans back from the write log**, by a reference of 24 bytes for each span; with no log, from a spool file of the same format (3.8).
7. **A changed text gets fresh piece numbers. A text that did not change keeps its part of the document** (3.6, gate 3c). Before gate 3c every replaced text counts as changed.
8. **The second rebuild of a trace and hour makes it PLAIN**: no pointer. A PLAIN hour proves every check, so it is never rebuilt again while its table lives.
9. **Identity of a piece is a 128-bit hash and the length** (3.3).
10. **Reads**: one resolver of owners for a trace and hour, with a byte limit and counts (5.1). A preview of 200 characters or fewer reads one document for a row.
11. **Search**: the exact scan search first; then the fast search, which must give the same answers on the same store. The reader budget counts what queries hold.
12. **Build**: gates 1, 2, 3a, 3b, 3c, 4, 5, 6. The store is correct with pieces on after each.

**The three biggest risks.** (1) The rate and the size of rebuilds in real traffic are not measured; before gate 3c the common pattern (a parent written again at its end) is a rebuild each time. (2) With `Durability::None` every write goes to a spool file: the import pays for it. (3) A phrase next to a filter that picks few spans can cost more than today.

---

## 0. Words used

- **Piece**, **own piece**, **pointer**, **owner**, **recipe**, **run**: as before. A recipe is the numbers of all pieces of one text, in order.
- **Glued pair**: two pieces whose numbers follow each other (n, n+1) and that are next to each other in the own text of one span.
- **Seam**: two pieces that follow each other in a recipe and are not a glued pair.
- **Stitch**: the words of the 8 positions before a seam and the 8 after it, with positions, not stored.
- **Table**: the writer's memory of one trace and hour: hash of a piece to its number.
- **Hour** of a span: `started_at.div_euclid(3,600,000)`.
- **W**: the words fields `w_in`, `w_out`.
- **Pending span**: a span that the writer took since the last commit. Its document is in Tantivy's buffer and cannot be read back.
- **Reference**: where the JSON of one pending span is in the write log or in the spool: 24 bytes.
- **Hard case**: a write after which I1 to I3 cannot be proved from memory.
- **Dirty**: a trace and hour that has a hard case in this commit.
- **Rebuild**: at the commit, a dirty hour is deleted and every document of it is written again.

## 1. The shape

### 1.1 In plain words

- A text under 256 bytes stays whole, as today.
- A longer text is cut (1.3). For each piece the writer asks the table of the trace and hour.
  - Not known: the piece is **own**. Its text goes into `input` or `output` of this span.
  - Known: a **pointer**. The span keeps the number (in the recipe, and as a term `r_piece`). The words of its pointer pieces that its own text of that field does not have go into W.
- **The copy rule** (F59, D89): a run of repeated pieces under 512 bytes, in a text that has other pieces too, stays own text.
- The own pieces of one text have numbers that follow each other. Own pieces that are next to each other in the text have positions that follow each other. Between two runs of own pieces is a gap (an empty value).
- At a seam the span keeps a stitch, when no span of the trace and hour has one for these two pieces, or when the span owns the second piece.
- The bytes at the end of a text that hold no word (at most 256) are kept apart (`r_in_end`, `r_out_end`).

### 1.2 Example: three spans of one trace, one hour

A to G are pieces of about 1 KB. Numbers in brackets.

| Write | Text | What the document gets |
|---|---|---|
| S1, the root, `upsert` at its start | input = A B C | `input`: 3 values. `p_in`: run 1..3. `o_in`: 3 values. No `r_in`. No stitch: (1,2) and (2,3) are glued |
| S2, a model call | input = A B C D, output = E | `input`: D [4]. `p_in`: 4. `r_in`: 1..4. `r_piece`: 1, 2, 3. `w_in`: the words of A, B, C that D does not have. Seam (3,4): S2 owns 4: a stitch in `x_in`. `output`: E [5] |
| S3, a model call | input = A B C D E F | `input`: F [6]. `r_in`: 1..6. `r_piece`: 1..5. (3,4) has a stitch in S2: none here. (4,5): 4 is of S2's input, 5 of its output: not glued, no stitch yet: a stitch here. (5,6): S3 owns 6: a stitch here |
| S1 again, `upsert` at its end | input = A B C, output = G | The input did not change: it keeps 1, 2, 3 (3.6, from gate 3c). The output is new: G [7]. The old document goes. S2 and S3 are not touched, and nothing is rebuilt |

A phrase of 5 words over the end of C and the start of D is found in the stitch of S2. S2 is an answer. S3 is found by the list `r_piece = 4` and its recipe (3 right before 4).

### 1.3 The cut (code: `crates/core/src/cut.rs`, `Cutter`; in the store since step 2)

1. **End bytes.** The bytes after the last word, at most 256, are taken off (`words_end`).
2. **A known end piece first.** NOT in the store, and not in step 3 (decision of 2026-12-01). In the bench only.
3. **Cut by content.** A gear hash; from 256 bytes on, a cut where the top 10 bits are zero; forced at 8,192 bytes.
4. **Move the cut forward to a safe border** where the piece has 8 positions or more.

- **C1** and **C2**: measured on 2,169,737 spans (`results/pieces-1d-TABLES.md` section 7), tested in `cut.rs`.
- **The cut depends on the text alone.** The rule "an unchanged text keeps its part" (3.6) and the rebuild need that.
- **What rule 2 is worth, measured** in the first bench step (`results/pieces-real-TABLES.md`, section 7): 0.73 points of raw on `heavy`, 0.40 on `real-lmcache`, 0.47 on the full history, 0.05 on `real-swe-smith`. The numbers of F59 are WITH rule 2: a store without it is larger by about that much (**estimate**: another index shape). To measure in gate 3b.

### 1.4 The scope: one trace and one hour (kept)

- A span points only to a piece of its own trace, owned by a span that starts in the same hour.
- The hour: `drop_before` removes every span before a whole hour (`Writer::finish_drop` in `store.rs`: one delete of `started_at < cutoff`). The trace: a delete for privacy removes whole traces (D46).

### 1.5 The three invariants

After every commit, for every live span E:

- **I1, pieces.** Each number in a recipe of E has exactly one live document that owns it, of E's trace and hour.
- **I2, words.** For each text field of E: W holds exactly the words of E's pointer pieces of that field that E's own text of that field does not have.
- **I3, seams.** For each two pieces (x, y) that follow each other in a recipe of E: they are a glued pair in a live document, or a live document of the trace has a stitch for (x, y). And a span that has a seam (x, y) and owns y has the stitch itself.

A number names the same bytes for ever: it is never used again (D81), and a text keeps a number only when the text is equal (3.6). So a stitch or a piece in a dead document still says the truth. The search may use it. It must never need it.

### 1.6 The bytes (measured and timed in the bench, F59; store / raw, zstd 9, 1 MB blocks)

| Data set | Today | 1e | 1f | Stitches, % of raw | W, % of raw |
|---|---|---|---|---|---|
| `heavy` | 0.423 | 0.253 | 0.246 | 0.39 | 6.57 |
| `small` | 0.440 | 0.445 | 0.420 | 1.45 | 5.10 |
| `real-swe-smith` | 0.330 | 0.295 | 0.292 | 0.42 | 1.51 |
| `real-wildchat` | 0.591 | 0.581 | 0.578 | 0.18 | 2.05 |
| `real-lmcache-new` | 0.372 | 0.345 | 0.343 | 0.40 | 1.51 |
| `real-lmcache` | 0.268 | 0.051 | 0.041 | 0.10 | 1.27 |
| full history | 0.247 | 0.066 | 0.051 | 0.14 | 1.60 |

Source: F59, `results/pieces-1f-TABLES.md` section 1. Throw-away indexes, not a store. **The store will differ** in known ways: no rule 2 (larger); the stored previews (larger, 5.3); no recipe for a text with no pointer (smaller); the gap of 64 (smaller: 0.56 points on `real-swe-smith`, measured, 2.3). The real sizes are the first result of gate 3b.

## 2. The schema of step 3: schema 11

### 2.1 The fields of pieces (on span documents)

| Field | Since | Tantivy options | Value |
|---|---|---|---|
| `p_in`, `p_out` | 10 | `u64`, `FAST` | The numbers of the span's own pieces of this text, as runs (`first << 8 \| count - 1`). The numbers follow each other, so the values are one long run cut at 256 pieces |
| `o_in`, `o_out` | 10 | `u64`, `FAST` | For each own piece: `end position << 1 \| gap` |
| `r_in`, `r_out` | 10 | `u64`, `FAST` | The recipe, as runs. **Only when the text has a pointer** (2.2) |
| `r_in_end`, `r_out_end` | 10 | text, `STORED` | The end bytes |
| `r_piece` | 10 | `u64`, `set_indexed()` | One term for each pointer piece, once. Also for a piece that the span owns and has a second time in a text |
| `w_in`, `w_out` | 10 | text, `Basic`, tokenizer `whitespace`, not stored | W: I2 |
| `x_in`, `x_out` | **11** | text, `WithFreqsAndPositions`, no fieldnorms, not stored; every value is given as tokens (`add_pre_tokenized_text`) | The stitches of the text, as one value. The stitch of the seam before piece i of a text of n pieces has slot `n - 1 - i`: the positions `slot * 32 .. slot * 32 + 31`, the first word after the seam at `slot * 32 + 16` (as the bench, `stay.rs`, `Kept::new`) |
| `pv_in`, `pv_out` | **11** | text, `STORED` | The first 200 characters of the text, when a pointer starts inside them (5.3) |

- Value j (not empty) of `input` is own piece j: number `first + j`, value j of `o_in`. An empty value of `input` is a gap.
- A pointer is in `r_in` and in `r_piece` only.
- Version 3 had two more columns (`s_in`, `s_out`: which seams have a stitch) for the writer after a restart. They are not needed: after a restart the writer does not ask which seams have a stitch; a replaced span that has a pointer is rebuilt with its hour (3.7). The reader gets the two pieces of a stitch from the slot and the recipe, as the bench does.
- The size of a stitch is 8 positions (D89). With 8, a phrase of 9 positions or fewer over a seam is whole inside the stitch.
- That a value given as tokens keeps its positions: tested in the bench (`stay.rs`, `the_slots_of_stitches`), and the review read it in Tantivy's source. To test on a store in gate 1.
- `meta.json` and each S3 manifest grow by 4 fields: **estimate** 1 KB (2.6 KB for the 11 fields of schema 10).

### 2.2 A text with no pointer has no recipe

`r_in` is written only when the text has a pointer. A reader takes the own numbers as the recipe when `r_in` is empty. In step 2 the three columns cost 0.69 points on `small`, where 70% of the cut texts are one piece (F58). **Estimate**: about a third of that is saved (`r_in` and `p_in` have the same values there). "The text has a pointer" is then one look at the column.

### 2.3 The gap: 64 positions, a guard, and the size limit of today (decision of 2026-12-01)

Today an empty value is 4,096 positions (`tokenizer::GAP`, D80), and a phrase of 4,096 positions or more is refused (D82; `query.rs`, `MAX_PHRASE_POSITIONS`, which is `GAP`). The gap costs 0.56 points of raw on `real-swe-smith` and 0.04 on `heavy` (**measured**, `results/pieces-1f-TABLES.md` section 6: 64 against 4,096).

- **The gap becomes 64 positions.** No store has a gap today (`Fields::to_doc` never adds an empty value).
- **The guard.** A phrase can match over a gap only when the query leaves out 64 positions or more between two of its words that follow each other. A position is left out where a word too long to index stands (`tokenize` keeps the positions). So: take the DISTINCT positions of the words of a part, in order; when two neighbours are more than 64 apart (64 positions or more left out between them), the query is refused (`InvalidQuery`). 63 left out: answered.
- **Run** (section 17): on an index with the store's schema and analyzer, a phrase and a regex phrase with fewer than G positions left out never matched over a gap of G; the first match is at exactly G; with a word too long to index on both sides of the gap, at G + 2. For G = 4,096 and for G = 64.
- **The size limit is a number of its own**: `MAX_PHRASE_POSITIONS` stays 4,096 and no longer follows the gap. It bounds the work of one query (the review: the bench's list of different words is quadratic, `one.rs`, `Phrase::weight`; the store uses a map).
- **What it costs today's API:** the size limit: nothing, it is D82 as it is. The guard: a part with 64 or more words too long to index in a row (each 256 bytes or more: 16 KB of such words with no shorter word between) is refused; today it is answered when the part is under 4,096 positions. It goes into the three READMEs, D80 and D82, and `testdata/query-examples.json` gets a case.

### 2.4 Old stores, and what does not change

- A store of schema 10 is refused at `open` (`check_schema` in `store.rs`). The way up: `export` with the old build, `magpie-server import` with the new one (D45, D53).
- `error`, `attributes`, `events`: not cut. No new document type: the span index holds spans only.
- The commit payload (`CommitInfo`: `next_piece`) does not change.

## 3. The write path

### 3.1 `Store::add`: no change

`Store::add` (`store.rs`): `normalize`, `settle_cost`, the mask (`Mask::span`), the log record (`self.record`), then `prepare_spans`. The cut and the hash see masked text only (D77). **Run** (section 17): the record in the log file holds the masked text and the settled cost.

### 3.2 The threads. Documents go to the index in the order of the queue

| Where | Today (step 2 with the test switch) | Step 3, for a store that has or makes pieces |
|---|---|---|
| Caller's thread, `Store::add`, `prepare_spans`, `Fields::to_doc` | the log record; validate, `SpanFact::of`, the cut, the values | The log record, with the byte range of each span in it (3.8). Validate, `SpanFact::of`, the cut (one tokenizer pass), a hash of each piece and of each text. `to_doc` leaves a cut text out of the document |
| Writer thread, `Writer::apply`, for each span in the order of the queue | the trace number, the piece numbers, the delete of an `upsert`, `add_document` | The same, and before `add_document`: the check of the old version (3.7), the table look-up of each piece, the values, W, the stitches (3.5). **The document goes to the index at once**, after the delete of an `upsert`, as today |
| Writer thread, `Writer::commit_inner`, at its start | | The rebuild of each dirty trace and hour (3.7) |
| Tantivy's indexing thread | tokenizes all text, between two commits | tokenizes own text and W, between two commits |

- **The order of decisions** is the order of the queue, which is the order of the log (`Store::submit` appends the record and sends the message under the log's lock). `prepare_spans` runs before that lock: nothing on the caller's thread may depend on another span.
- **Today's delete of an `upsert` stays as it is and where it is**: the two terms `trace_id` and `span_id`, with no hour, right before the `add_document` of that span (`apply`). So `upsert(s, hour 1)` then `write(s, hour 0)` leaves two documents, and the other order one. **Run** on the store of today (section 17). Finding N1 came from another order; it has no place here.
- **The time order of an import stays** (D53; `crates/server/src/import.rs` sorts by the minute first): documents reach Tantivy's buffer in the order they were sent. D55 stays: a span of a trace that is new in this commit asks for no delete (`PendingTrace::new`).
- **The memory model stays**: a document that the writer took is Tantivy's (3.10).
- **One detail.** A write to a trace and hour that is already dirty is not given to the index: the rebuild of the commit adds it. Its facts, its delete (for an `upsert`) and its reference are made as for any write.
- A text with no pointer costs no tokenizer pass on the writer thread.
- A store with no piece and the option off (`next_piece` is 0) runs today's `apply`, with no reference and no spool.

### 3.3 The identity of a piece

**A piece is known by a hash of 128 bits and its length. This is identity by chance, not by proof.**

- The hash: two SipHash values of the standard library (`RandomState`), with keys made at `open`, kept in memory only. The input: the hour, the length, the bytes. The caller's thread makes it.
- **A table hit compares the bytes when the owner's bytes are in memory**: the owner is a span of the same batch (the texts of a batch stay in memory until `apply` has done the whole batch; the queue counts them until then), or the same span. A hit with other bytes is not a hit: the piece is own, gets a fresh number, and is not put in the table. It is counted.
- **Else the hash is trusted**: the owner is in Tantivy's buffer or in the index. A compare would read a stored document, or a log record, for each pointer.
- **The chance** that two unequal pieces of one length have one hash: 2^-128, if the two values act as random numbers (an **assumption**: SipHash is a keyed function, and the keys never leave the process). For a table at its limit of 65,536 pieces: at most 2^-97 (n² / 2^129). For 10^12 such tables: under 10^-17 (**estimate**).
- **The hash of a text** (over its piece hashes and its end bytes) is used in 3.6. Two texts with one such hash are **equal by the hash**, with the same chance: 2^-128 for two given texts. They are not proved equal.
- **The test hook stays**: `testing::PIECE_HASH` gives two unequal pieces one hash. In one batch they must stay two pieces. Over two batches the second span points to the first piece: the test writes this down, so that a change of the rule shows. The same hook for the hash of a text.

### 3.4 The table

In `Facts` (`store.rs`): one table for each hour of the trace that has a cut text. `apply` moves the tables of a trace from the cached `Facts` into its `PendingTrace` at the first write to the trace in a commit (not after a `delete_trace`: `reset`); `commit_inner` puts them back with the facts (`self.cache.put`).

| Part | What it holds | Bytes |
|---|---|---|
| An entry | hash (16), number (8), length (4), flags (1): POINTED, GLUED | 32 |
| The index of the entries by hash | places (as `Big::places`) | about 6 |
| `stitched` | the seams that have a stitch: (x, y) to one flag: RELIED | about 30 |
| On `SpanFact` | one pointer more. Behind it, for each cut text: its hash (16), its first own number (8), its count of own pieces (4); and the seams this span made the first stitch for (16 each) | 8 for each span; about 32 for each cut text |
| On a pending span | its reference (3.8) | 24 |

All byte numbers: **estimates** from the structs. To measure with a test like `cache_memory`.

- POINTED: a pointer was made from this entry. RELIED: a later span has this seam and made no stitch. GLUED: this piece and the next number are a glued pair. **The two first flags only ever say "dirty".** No piece changes its owner but in a rebuild.
- **The state of a table.** WHOLE: it knows every live piece of the trace and hour (a trace that is new, or after a rebuild). SINCE: it knows every piece made since it started, and older pieces exist (a trace that was not in the cache). PLAIN: it never learned and never will: its stop place is 0, the hour makes no pointer (3.7). An hour that is dirty has no table until its rebuild.
- **The piece part of a span fact is known or not known.** Known: `apply` or a rebuild set it. Not known: the fact was read back from the index (`committed_facts` in `trace.rs` reads columns; it has no hash of a text), or the span was written to a dirty hour and the rebuild has not run yet.
- **What is in a table is exact.** An entry is made when its piece is made and is never read back from the index one by one. A flag is set when its fact happens.
- **The limit is hard: 65,536 entries for a trace.** At the limit the table stops learning: a later new piece is own and is not put in. The table keeps the piece number at which it stopped (the stop place). An own number at or above it has no entry and no pointer: that is known, not guessed. Nothing is removed for room, in a commit or in one batch. The same for `stitched`: at 65,536 seams it stops, and every later seam gets a stitch in its own span. An old entry can still give a pointer after the stop, and then gets POINTED: the table does not start to learn again.
- An entry goes only with: its text, when 3.7 proves that nothing needs it; its hour, when the hour gets dirty; its trace.

| Event | Code read | What happens to the tables |
|---|---|---|
| A commit | `commit_inner`: the cached facts are taken (`self.cache.take`) and put back (`self.cache.put`) | They go back with the facts |
| `delete_trace` | `apply`: `delete_term(trace_id)` on both indexes, then a new `PendingTrace { reset: true }` | The pending tables go with the old `PendingTrace`; the cached ones are not taken after a reset, and `commit_inner` makes the facts new |
| `delete_traces` | `delete.rs`: the commit before it, then `self.cache.forget_nums` | Go with the facts |
| `drop_before` | `drop_old`: the commit before it; `drop_inner`: `self.cache.forget_before(cutoff)` | Go with the facts of every trace that starts before the cutoff |
| A commit fails | `Writer::forget`; the store then refuses every write (`Shared::failed`) | The whole cache goes |
| A trace leaves the cache | `FactCache::shrink` | Its tables go with it |
| `open`, `repair`, replay | | No table |

### 3.5 One span on the writer thread

In `apply`, for a span of an hour that is not dirty:

1. **An `upsert`: the old versions** (3.7). A text that did not change keeps its part (3.6, from gate 3c). A hard case: the hour of the old version gets dirty. Else the entries of each old text that is changed or gone are taken out of the table, and the seams it made the first stitch for out of `stitched`, BEFORE the new text is planned: a new text must never point to a piece of the version it replaces.
2. If the hour of the new span is dirty now: stop here (3.2, the detail).
3. For each cut text that is new or changed, for each piece by its hash: no entry: **new**. An entry: a **pointer**; the entry gets POINTED. In a PLAIN hour every piece is new and none is put in the table.
4. The copy rule: a run of pointers under 512 bytes, in a text that has other pieces, becomes own. A second time of one piece in one text is a pointer to the span itself.
5. Numbers: the own pieces of the text (new pieces and copies) get numbers that follow each other, from `Writer::next_piece`. New pieces go into the table; copies do not. **A guard**: a run holds its first number in 56 bits (`cut::runs`: `first << 8`). When `next_piece` plus the pieces of the span would pass 2^56, no text of the span is cut: it is written whole, as a store with no pieces writes it. No number wraps.
6. **For every cut text, also one with no pointer**: the glued pairs and the seams. Two pieces that follow each other in the text are glued when both are own here and next to each other (their numbers then follow each other): the first gets GLUED. A pair of two pointers is glued when the table says GLUED for the first and the second is the next number. Every other pair is a seam.
7. A seam (x, y) gets a stitch here when y is own here, or when `stitched` does not have (x, y) (this span is then the first, and its facts say so), or when `stitched` stopped learning. Else the entry gets RELIED.
8. For a text with a pointer: one tokenizer pass for W (I2), the words of the stitches, and the stored preview (5.3).
9. The delete of an `upsert` as today, then `add_document`. The facts of the span get their piece part.

### 3.6 A text that did not change keeps its part of the document (gate 3c)

**This is the one refinement of the rule "an upsert gives fresh numbers".** Without it the common pattern is a hard case each time: a parent span is written at its start, its children point to its input, the parent is written again at its end with the same input.

The rule. A text of the new version **keeps its part** when all of this holds:
1. the old version is **one** document (pending or committed), in the **same hour**, and its facts are in memory with their piece part known;
2. the hash of the text is the hash of that text of the old version (the two texts are equal by the hash, 3.3; the cut is then the same);
3. the table has every piece of it, and steps 3 to 7 of 3.5, run with "a piece whose entry has a number of the old own run is own", give the old own run again: the same count, and for each own piece with an entry, the same number at the same place.

Then the new document gets, for that text, the same own numbers, the same recipe and the same stitches, made again from the text that came (the values, the end bytes, W and the words of the stitches are written whole into the new document; numbers alone are not enough). The seams this span made the first stitch for are taken out of `stitched` before the plan and come back in step 7, with their RELIED flag. Every other text of the span is new or changed: fresh numbers.

**Why this keeps I1 to I3.** For that text the piece fields of the new document are the piece fields of the old one. The old document goes and the new one comes in one commit. So every pointer to its pieces has its one live owner (I1), W is made from the same text and the same pointers (I2), and every glued pair and every stitch is there as before (I3). No other document is read or written.

**When it does not apply** (each is then a text that is changed, and 3.7 decides):

| Case | Why |
|---|---|
| After a restart, or the trace left the cache | The facts were read from the index: no hash of a text |
| The table stopped learning before the text was written, or the hour is PLAIN | No entries for its pieces. (Nothing points to them either: no hard case, fresh numbers) |
| Two or more live copies of the span id | Not one old document |
| The span moves to another hour | The pieces are of the old hour |
| An old version that a later `upsert` of the same commit replaced | Each `upsert` is checked against the version before it; that works the same |
| The hour was rebuilt since | The rebuild set new facts: they are then the old version |
| A later build with other cut rules | The pieces differ: the check of point 3 fails |

**Why it is not "the same numbers for kept pieces".** If the new version kept each old piece that is still in its text, the own numbers of one text need not follow each other, a pair that was glued can come apart, and a pair of old numbers in a new order is a seam with no stitch (finding 5 of the first review). Here a text keeps all of its part or none of it. A piece never keeps a number on its own. The own numbers of every text follow each other, always.

**Why the hash of the text, and not only the entries**: a copy (3.5, step 4) has no entry of its own. Two texts that differ only in a copy would pass the check of the entries, and a number would name two different byte strings.

### 3.7 The hard cases, the dirty mark, and the rebuild

**A hard case is a write after which I1 to I3 cannot be proved from what is in memory.** Not known always means dirty.

| # | The write | What must be proved, else the hour of the old version is dirty |
|---|---|---|
| 1 | An `upsert`; an old version has its piece part known, and a text of it is lost (changed, gone, in another hour; before gate 3c: every text) | For each own number of that text: an entry, or the number is at or above the stop place of the table. No such entry is POINTED. No seam the old version made the first stitch for is RELIED |
| 2 | An `upsert`; the piece part of an old version is not known (after a restart, an eviction, a trace too big for the cache) | **Read only what is needed**, from the last commit. The columns of the old document: no value in `p_in`, `p_out`, `r_in`, `r_out`: nothing to prove. A value in `r_in` or `r_out` (it has a pointer, so it can have a stitch that another span needs): dirty. Own pieces only: a look in the word list of `r_piece` of each segment for a term inside its own run (**run**: the terms are in the order of the numbers, section 17). None: nothing points to it. One (also of a dead document: a false alarm is safe): dirty |
| 3 | A new span (`write`, or an `upsert` of an id that is not there) | Always proved: a new document changes no other. In a trace that was not in the cache it starts a SINCE table |

- **A span id with two or more live copies** has one fact for each copy (a fact is made for each document). An `upsert` checks each copy by row 1 or 2. No text is kept (3.6). Two copies are no hard case by themselves.
- **A PLAIN hour proves row 1 for every write**: its stop place is 0, so every own number is at or above it, and it has no stitch. So a PLAIN hour is replaced as today, also with two copies, and is never dirty again while its table lives.
- In row 2 no pending span can point to a piece of the old version: a pointer is only made from a table entry, and the table has none for it. So the last commit is the whole truth there. The cost of row 2: the two terms of the old document in each segment, its columns, and one range look for each own run in each segment.
- `delete_trace`, `delete_traces` and `drop_before` are not hard cases: owner, pointers and stitches go together (1.4). No call deletes one span.

**The dirty mark.** `PendingTrace` gets the set of its dirty hours. At the mark the table of that hour is dropped. From then on a write to that hour is not planned and not given to the index (3.2).

**The rebuild of a dirty hour**, in `commit_inner`, before the summaries and before the first of the two commits:

1. **The final documents of the hour**, from the whole trace:
   - **committed**: every live document of the trace in the last commit (`Writer::view`) that starts in the hour: the term `trace_id`, each document by its address, the time and the span id from the columns. By document, not by span id: two live copies are two documents. Without the span ids in `PendingTrace::replaced` (an `upsert` of this commit replaced them, in whatever hour its new version is). None at all after a `delete_trace` (`reset`);
   - **pending**: every fact in `PendingTrace::facts` that starts in the hour, with its reference. These are exactly the spans of this commit that are left: an `upsert` already took the versions before it out (`Facts::take`, in `apply`).
2. **One delete**: "the term `trace_id` and `started_at` in the hour". It kills every committed document of the hour and every document of the hour that this commit already gave to the index. **Run** (version 4, section 17): this delete kills a document of the last commit and one added before it in the same commit, not one added after it, not one of another trace or hour.
3. **The adds**, after the delete: the committed documents in the order of the index, each read whole through the resolver (5.1); then the pending spans in the order of the queue, each read back by its reference (3.8) and made into a document again (`to_doc`, the cut and the hash, on the writer thread: the cut needs the text alone). Step by step as 3.5, from an empty table: fresh numbers, a new deduplication. In a PLAIN hour: every piece own.
4. The table is WHOLE. Each fact of the hour gets its piece part again. **The facts themselves are not touched**: no fact is taken out or put in, nothing goes into the saved sums, the summary and the session rows are made from the facts as in any commit, and `Writer::text_bytes` and `Writer::spans` (D42) do not count a document that is only written again.
5. **The second rebuild of the same trace and hour while its table lives makes it PLAIN.**

- **Why the plan covers the whole trace**: `PendingTrace::facts` and `PendingTrace::replaced` are of the trace, not of an hour. A span that moved from hour 0 to hour 1 is in `replaced` (so it leaves the committed part of hour 0) and has a pending fact in hour 1.
- **The order of the operations.** Every delete of this commit for the trace has a lower operation number than the adds of the rebuild: the deletes of its upserts were given in `apply`, the delete of the rebuild right before its adds. Tantivy applies a delete to documents with a lower number only (`index_writer.rs`, `delete_query`). So no delete can kill a final document.
- **Where the rebuilt documents land**: in the newest segment, at the commit, as the new version of an old span does today. A rebuilt hour of long ago makes that segment cover its time too. **To count** in gate 3a.
- **A trace with more spans than `trace_cache_spans`** has no table that lives: its hours are PLAIN from the first commit that sees it so large. Its documents are then own-only and nothing points to them, so row 2 finds nothing.
- **With the option off**, a rebuild writes every span of the hour whole, as a store with no pieces does.
- **An error in a rebuild** (a document or a reference cannot be read) fails the commit before the traces commit. The store then refuses every write (`Shared::failed`); a reopen replays the log.
- Counts: `testing::WORK` gets "hard cases" (one number for each row), "trace hours rebuilt", "documents written by a rebuild", "spans read back from the log", "trace hours made plain", "texts kept".

**The true bound of rebuilds.** A table lives from the commit in which its trace enters the cache (or is new) until the trace leaves it. In one life a trace and hour is rebuilt at most two times; after the second it is PLAIN and proves every check. So: rebuilds of one trace and hour are at most two times the number of times its trace entered the cache. The test `plain_is_the_end` counts them.

### 3.8 The pending spans, read back from the write log or from a spool

A rebuild needs every pending span of its hour again, whole. Its document is in Tantivy's buffer. Its text is in the write log.

- **A record today** (`wal.rs`): `len u32 | crc32 u32 | seq u64 | JSON`, and the JSON is one `Op::Spans { replace, spans }` for a whole call: one record can hold many spans.
- **The reference of a span: 24 bytes.** The file (the number of its first record, 8), the byte place of the span's JSON in the file (8), its length (4), a checksum of these bytes (4). So one span is read back alone, with no parse of its record.
  - `Wal::encode` writes the same bytes as today, span by span, and notes where each span starts and ends, with its checksum (the caller's thread).
  - `Wal::append` gives back the file and the place of the record. `Store::submit` sends them with the message.
- **The records of a commit are there at its commit.** `append` writes each record to the file at once (`write_all`, no buffer in the process). A file goes only in `Wal::committed`, when a commit holds all its records, and `commit_inner` calls that after both commits. **Run** (section 17): with `Durability::Os` and `Disk`, right after `upsert` returns and before any commit, a second file handle reads the two records whole, with good checksums; after the commit they are gone.
- **The text in a record is masked and its cost is settled** (3.1). **Run.** So a span read back is the span that `apply` saw.
- **Reading back**: the bytes at the reference, the checksum, `serde_json::from_slice::<Span>`. One span is in memory at a time. One batch of any size is read span by span.
- **A replay** (`Store::open`): `Wal::open` reads each record whole, as today, and also gives the byte range of each span in it (a second pass over the bytes of the record). The files of replayed records stay until their commit (`sealed`), so their references hold.
- **`Durability::None`**: no record is written today (`Store::record` gives none; **run**). A store that has or makes pieces then writes a **spool**: the same record, with the same code, into a folder of its own that `open` empties; no flush; a file of it goes at the commit that holds its records. After a crash the spool is thrown away: with no log, what was not committed is lost, as today.
- **What the spool costs**: each write is coded as JSON and written to a file, as with `Durability::Os`. `magpie-server import` has `none` as its default. **Not measured**: gate 3a times the import with and without it. If it is over the stop rule: on paper first, (a) a spool only for spans with a cut text, with a delete of the rebuild that spares the others, or (b) no pointer to an owner that is not committed, so that only committed documents are ever rebuilt.

### 3.9 The write log, commits, `next_piece`

- A log record holds the whole span. Nothing about pieces is in the log or in the traces index. `Undo`, `repair`, `finish_drop`, `finish_delete`, `finish_spans` get no new case.
- Everything of pieces is in the span index, and one store commit is one Tantivy commit of it. There is no commit inside a record: a rebuild is a part of an ordinary commit.

### 3.10 The memory of the write path: what is true

Today (code read): a caller waits when `Shared::queued` plus its batch is over `max_queued_bytes`, but one batch goes in alone when the queue is empty, however large (`Store::submit`). A queued span counts its text, its error text and 4,096 bytes (`prepare_spans`). When `apply` has taken a batch, its documents are Tantivy's: its buffer has `writer_heap_bytes` and writes a segment to disk when it is full. `uncommitted_bytes` (text, 512 bytes and the previews for a span) starts a commit at `max_queued_bytes`; it does not count error text, attributes or events (the review showed it with 128 spans of 64 KB of error text). A replay reads every record that is not committed into memory at once (`Wal::open` gives a list) and commits once at its end (`Store::open`).

**Version 5 changes none of this.** It adds:

| What | Bytes | The bound |
|---|---|---|
| In the queue | 24 for each piece, 16 for each cut text | Counted in the bytes of the queue (`prepare_spans` adds them) |
| A reference for each pending span | 24 | With the fact of the span (about 450 bytes today); `FACT_BYTES` grows by 24 |
| The tables of pending traces | about 38 for each new piece | A new piece is 256 bytes of own text or more, so under 15% of the own text of the commit; and 65,536 entries for a trace |
| The byte ranges of the spans of a batch | 16 for each span | With the message of the batch, until `apply` has done it |
| A rebuild | one span whole (the largest span of the hour), its JSON for a pending span, the resolver (5.1: 16 bytes for each own run of the hour, and a cache of 32 MB), the new table (at most 65,536 entries) | One rebuild at a time |
| The spool, with `Durability::None` | on disk: the JSON of the writes that are not committed | Gone at the commit |

- **One oversized batch**: accepted as today, held in the queue as today. Its spans are read back one by one in a rebuild.
- **A replay**: as today, all records at once; then one commit with its rebuilds, one at a time.
- So: **the memory of the write path is today's, plus the rows above.** No row grows with the bytes of the texts but the tables (15%, with a hard limit for a trace).
- `Writer::text_bytes` (the merge limit, D42): no change; a rebuild does not count.

### 3.11 Merges

A recipe holds numbers of the store, never document numbers. A merge keeps the order of the values of a number column (F48). Owner and pointer can be in two segments for ever. `CappedMerges` needs to know nothing. A merge does not keep piece numbers in the order of the documents.

## 4. The cases, the sequences of the reviews, and the cost of the rule

### 4.1 Every case

| Case | What happens | Rebuild? |
|---|---|---|
| A span written again with the same input and a new output | From gate 3c: the input keeps its part; the output is new. Gate 3b: the input counts as changed | 3c: no. 3b: yes, when a span points to the input |
| A span whose output grows, and nothing points to the old output | Fresh numbers for the output; the old entries go | No |
| A span whose output grows, and another span quotes it | Hard case 1 at each update | Yes; the second makes the hour PLAIN |
| An owner's text changed, a span points to a lost piece | Hard case 1 | Yes |
| The span with the first stitch of a seam changed its text, a later span needs the stitch | Hard case 1 | Yes |
| A span moves to another hour | The old hour: every text is lost (hard case 1 or 2). The new hour: a new span | Only when the old hour needs it |
| A pointer span replaced, it owns nothing that is pointed to and made no stitch that is needed | Fresh numbers | No |
| A retry by `write`: the same span a second time | Two documents; the second points to the pieces of the first (POINTED) | No |
| Then an `upsert` of that id | Both copies are checked; the first copy's pieces are POINTED (the flag does not say that the pointer is the other copy) | Yes |
| A retry by `upsert` with the same text, the facts in memory | 3c: every text keeps its part. 3b: as a changed text | 3c: no |
| A retry by `upsert` after a restart | Hard case 2 | Only when it has a pointer or is pointed to |
| Two versions of one span in one commit | Each goes to the index in its turn; the second replaces the first as today | As the second |
| `delete_trace`, then new spans of the trace in one commit | As today; the trace starts again, table WHOLE | No |
| `delete_traces` (D46); a drop by hour (D40) | No code change: whole traces, whole hours. Both commit what is pending first | No |
| The option is off, the store has pieces | No new span is cut. An `upsert` is checked (no text is kept: nothing is hashed); a rebuild writes every span of the hour whole | As above |
| A purge (`purge_deleted`) | Segments with dead documents are written again | No |
| A big trace (`Big`) | The facts are found by span id, the entries by number | As above |
| A trace with more spans than `trace_cache_spans` | PLAIN | Once for each hour that still has pointers; then never |
| The import (`upsert`, time order; D53) | New traces: no old version, no read, the order of the queue. A second import over a store: hard case 2 | The second import: for each trace and hour with pointers |

### 4.2 The sequences of the reviews

**Finding N1.** One committed document (t, s). Then `upsert(s, hour 1)`, then `write(s, hour 0)`.
- No hard case (the old version owns nothing that is pointed to): `apply` gives the delete of the upsert, the document of hour 1, then the document of hour 0, in that order. Two documents, as today (**run**). In the other order (`write`, then `upsert`): the delete of the upsert kills the pending document of hour 0: one document, as today (**run**).
- With a hard case (the old version is in hour 0 and a span B points to its piece): the upsert makes hour 0 dirty; its delete is given; the document of hour 1 goes to the index at once. The `write` into hour 0 is not given to the index (the hour is dirty). At the commit: `replaced` has s, so the old document is not a final document of hour 0; the pending fact of the `write` is. The rebuild deletes hour 0 and adds B and the new s of hour 0. The document of hour 1 was added before that delete, but it is of another hour: it stays. Two documents of s, and B owns its piece. In the other order the `write` into hour 0 comes first (given to the index, or not if the hour is dirty already), then the upsert takes its fact out (`Facts::take`) and its delete kills its document: the final documents of hour 0 are B alone.

**Finding 1 of the first review.** Owner O (piece A) is committed at record N. One `upsert` batch, record N+1: a new span B with A, a span Z of another trace, a new O without A. `apply`: B points to A (POINTED) and goes to the index; Z goes to the index; O: A is POINTED: the hour is dirty; the delete of O is given; the new O is not given to the index. At the commit of N+1: the final documents are B and the new O (both pending, both read back from the log). One delete of the hour, then B (it owns A now) and O. One commit with the payload N+1 in both indexes. A kill between the two commits: `open` repairs (`trace_seq > span_seq`) and the replay does it again.

**Finding 2 of the first review.** O owns A. `write` two times for (t, b): B1 with A and U, B2 with V. `upsert` O without A: dirty. The rebuild reads O's hour by document: O (in `replaced`: left out), B1, B2. Both are written again.

**Finding N4.** A PLAIN hour; `write` one more copy of an id, commit, `upsert` that id. Both copies are checked by row 1: their own numbers have no entry and the stop place is 0: proved. The delete of today, the new document. No rebuild, however often.

### 4.3 What the rule costs

**The common agent pattern**: a parent written at its start, children that point to its input, the parent written again at its end with the same input and a new output.
- **Gate 3b (no text is kept): a rebuild of the hour at each such second write, and PLAIN after the second.** It is correct and it is the slow form. Gate 3b measures it as the upper end.
- **From gate 3c: no hard case**, under the limits of 3.6: one old document, the same hour, the facts in memory with their piece part, and a check that passes. In the live scenario of the bench every span is written two times just so (`bench/magpie/src/main.rs`, `to_span_v`: the start version has the input and no output). **Estimate from the rule: 0 hard cases there while the traces stay in the cache. Not measured, and not a claim about the real upsert path before it is built.**

**Costs that stay, said plainly:**

| Case | Cost |
|---|---|
| A growing output that nobody points to | No rebuild. But the whole span is cut, hashed and indexed again at each update, as today's `upsert` indexes it again. **To count**: bytes of changed texts written again |
| A growing output that other spans quote | A hard case at each update that reaches a commit: the hour is rebuilt, and after the second time it is PLAIN (no pointer, the store size of today for that hour). No cheap rule was found that is sound: to keep the old document alive only as an owner breaks the span index (the table of the direction, row 9). **To count**: trace hours made plain |
| A POINTED or RELIED flag whose user is gone | The flags are never cleared. A needless rebuild; it makes the flags exact again |
| A retry by `write`, then an `upsert` | One rebuild (4.1) |
| After a restart or an eviction | No text is kept. A rebuild for each trace and hour whose replaced span has a pointer or is pointed to. Else one look in a word list |
| A span that crosses an hour | No pointer over the hour line: its repeats are stored once more in the new hour |

**To measure, with `pieces` on**, in gate 3b (no keep) and again in gate 3c:

| Run | What is counted |
|---|---|
| `PIECES=1 bench/magpie/run.sh small zstd9-b1048576 live` | upserts; texts kept; hard cases by row; trace hours rebuilt; documents written by a rebuild; the largest rebuild; trace hours made plain |
| `magpie-stress updates` | the same, and the commit time with and without a rebuild in it |
| `magpie-stress soak` | the same over hours, with evictions: rebuilds for each time a trace comes back |
| The same live run with one close and reopen in its middle | the rebuilds after a restart |
| `bench/import/run.sh` two times on one store | the rebuilds of a second import |

**Stop rule (gate 3c).** In the live scenario and in `updates`: more than 5% more span documents given to the index than upserts made (documents written by a rebuild / upserts above 0.05), or a commit that takes more than two times as long with its rebuilds: stop, and design a faster path on paper first.

**The faster paths, in the order to think about them** (none is designed): (1) a rebuild leaves a document with no pointer as it is; (2) a text that starts with its old text keeps the part that is equal (the own numbers of a text are then two runs: the seam rule must be shown again).

## 5. Reads through owners

### 5.1 The resolver of owners

One piece of code for `get_span`, `get_trace`, `export`, a long preview and the rebuild: **the resolver of one trace and hour**.

1. **The map**, made once: in each segment whose `started_at` range covers the hour, the list of the term `trace_id`; for each live document, its own runs (`p_in`, `p_out`). Columns only. The map: own run to document, 16 bytes for each run. **One visit of the columns for each document of the trace and hour, once for a resolver, not once for each text that is read.**
2. **The bytes of a piece**: from a cache with a byte limit, else from the stored document of its owner: only the values that are asked for are copied out (a reader of chosen values, as `ParentOf` in `export.rs`), in doc store order when several are asked at once.
3. **Over the limit** the pieces used longest ago go. A piece that is asked for again is read again. So the bound is on memory, not on reads.
4. A piece with no live owner is an **error** ("the store is damaged"), never a shorter text.

| Caller | Limit of the cache | Why |
|---|---|---|
| `get_span`, a long preview, the writer's `stored_texts` | 4 MB for a call | One span |
| `get_trace` | none needed | Below |
| `export` | 64 MB for the export | Many spans of many traces, in time order |
| A rebuild | 32 MB | The own text of one trace and hour |

**The counts**, in `testing::WORK`: column visits (documents whose own runs were read for a map); owner documents read (stored documents read for a piece of another span); bytes put together (the bytes of the texts that were built). A cache miss is an owner document read.

**What a rebuild costs, from this.** Each document of the hour is read once for itself. Each pointer piece comes from the cache, or costs a read of its owner. The own text of the hour is what the cache must hold; when it is larger than 32 MB, owners are read again. The bytes put together are the bytes of the whole texts: for a trace where each call holds its history that is much more than the bytes on disk; it is what the first write of those spans cost. The test `a_trace_of_100000_spans_work_count` holds the counts to these rules: column visits are the documents of the hour (once); owner documents read are at most the pointer runs of the recipes, also with a cache of a few KB; nothing grows with the square of the spans but the bytes put together.

### 5.2 Each read call

| Call | Today (code read) | With pieces | Other documents read |
|---|---|---|---|
| `get_trace` (`query.rs`) | every stored document of the trace, in address order | **Two steps**: read every document of the trace in address order, as today, and keep the own values; then build each text from them. Every owner is one of these documents. The memory is the trace, which the call gives back anyway | **None** |
| `get_span` (`export.rs`) | one stored document | The document, a resolver, its owners, with a store reader that keeps a few blocks (`doc_cache_blocks`) | **Measured** in the bench, step 1d (`results/pieces-1d-TABLES.md` section 4): median 0 to 2, 99th percentile up to 90. Blocks unpacked and column visits: **OPEN** (gate 3b) |
| `trace_spans` | columns, and the parent id (`ParentOf`) | No change | None |
| `export` | a segment is opened at its earliest start; **a segment with no matching row is dropped at once** (`Export::open_segment`: `rows.is_empty()`) | **Owners are looked for in a list of ALL segments of the commit, kept apart from the rows.** A segment leaves that list when the export has passed the end of the hour of its last span, whether it has a matching row or not. So an owner that the filter does not match, and an owner that starts later than its pointer (the same hour), are found | **Not measured** |
| `search_query` with `preview_chars` up to 200 | one stored document for each row (D73) | **One stored document for each row** (5.3) | None |
| `search_query` with more than 200 | one whole stored document for each row | The owners of the pieces that hold the characters asked for | Counted |
| `find_traces`, `find_sessions`, `get_session` with previews up to 200 | from the summaries (D71) | No change: `SpanFact::of` takes the previews from the whole span | None |
| The same with more than 200 | one stored span for each text that is longer than the kept part (`trace_texts`, `stored_texts` in `query.rs`) | That span and the owners of the pieces asked for | Counted |
| The writer's `stored_texts` (`commit_inner`: a preview of 200 characters of an old span) | one stored document | One stored document (5.3) | None |
| The writer's rebuild (3.7) | | Every committed document of the trace and hour, through one resolver | Counted |

### 5.3 The stored preview (in gate 3b, with the pointers)

**Rule: when a pointer piece starts inside the first 200 characters of a text (`KEPT_PREVIEW_CHARS`), the span stores those 200 characters in `pv_in` / `pv_out`.** Characters, not bytes. A pointer that starts at character 200 exactly (the first character that is not asked for) needs none.

- `text_start` for 200 characters or fewer: from `pv_*` when it is there; else the own values hold them. So a page of 50 rows reads 50 stored documents, as today (2.9 to 6.2 ms, D74).
- **The bytes: to count in gate 3b** with `disk::parts`, on all seven data sets. Stored only. **Estimate of the most it can be**: 200 characters for each text with a pointer, before compression: 271,853 such texts on `small` (`results/pieces-1f-small.json`), so under 4.8% of raw before zstd. Stop rule: more than 0.3 points of raw on a data set: look at that data set before gate 4.

## 6. Search in the store

`Store::build` (`query.rs`) makes one Tantivy query that gives span documents. That stays.

### 6.1 What `build` makes for `text`

| The text | No segment has an `r_piece` term | Gates 3b and 3c (pointers, no fast search) | From gate 4 |
|---|---|---|---|
| One word | today's query, the same code | today's query on the own text OR the scan search (6.6) | `Word` (6.2) |
| A phrase; each part of `words` | today's | the same | `PiecePhrase` (6.3) |
| `contains` / `prefix`, one word | today's | the same | `Within` (6.4) |
| `contains` / `prefix`, several words | today's | the same | the scan search; from gate 5: 6.5 |
| `errorText` | today's | today's (`error` is not cut) | today's |

- The query words come from the plain analyzer (`tokenize`), as today. The guard and the size limit of 2.3 are checked in `build`.
- **The text condition goes last in the AND**: Tantivy does not ask the second query for a segment where the first has no document (F51).
- Piece numbers are `u64` in every part of the search (the bench has `u32`).

### 6.2 One word: `Word` (from `join.rs`, timed in F59)

The union of four lists. The list of a word in `input` and its list in `w_in` never share a span (I2). When the two lengths of a text field sum to the segment: "all documents". A count with no deleted document in the segment and the word in one text field only: the sum. A count goes through `Weight::count` (Tantivy 0.27, `src/collector/count_collector.rs`). **Timed** (F59, bench): the list of a word at 0.99 to 1.18 times today; the count of a word in most spans from 376 times today to 0.5; the count of a rare word still 1.17 to 2.10 times (microseconds each): **OPEN**.

### 6.3 A phrase: `PiecePhrase` (from `one.rs`)

One `Query`. Its `Weight` holds the searcher. For a segment X the answer is A, B, C, and for a long phrase D:

| Part | What | The source segments Y |
|---|---|---|
| A | The plain match in the own text of X (`input`, `output`) | X |
| B | A match of A in a span of a segment Y, inside pieces `lo ..= hi` of one own run with no gap between them: the spans of X in the list `r_piece = lo` whose recipe names the run | The segments that OWN a number X points to: the pieces of the match are own pieces of Y |
| C | A phrase of 9 positions or fewer over a seam: the match of its words in a slot of `x_in` / `x_out` of Y. The slot and the recipe give (x, y). The span with the stitch is an answer. The spans of X in the list `r_piece = y` whose recipe has x right before y are answers | **The segments whose OWNED range or whose POINTER range overlaps the numbers X points to** (`one.rs`, `Pass::seam_answers`). A span with a stitch need not own a piece: it can point to both pieces of the seam |
| D | A phrase of 10 positions or more: the spans of X with every word in the own text or in W and a pointer, that are not in A or B, are tested against their recipes; the pieces are read in the text of their owners (`Pass::field`, `walk`, `side`). Needs the owner of a piece by its number (6.7) | The segments that OWN a number X points to |

- **Checked: where the design chooses by owned numbers.** B and D read the TEXT of a piece: only its owner has it: owned is right. C reads a STITCH: any span with the seam can have it: owned or pointer. The resolver of reads (5.1) looks for owners: owned. The look of 3.7, row 2, asks who POINTS: the pointer terms. The export looks for owners by time, in all segments (5.2). No other place chooses segments by piece numbers.
- **Why A, B, C are all answers for 9 positions or fewer.** A middle piece has 8 positions or more (C2), so such a phrase lies in one piece or over one border. In one piece: A for the owner, B for the pointers. Over a border: a glued pair gives A and B; else it is a seam, and I3 gives a live stitch, in a span that has y as an own piece or as a pointer: its segment is in Y of C. A span with the seam points to y, or owns y and has the stitch itself.
- **Each word at each place is a requirement of its own.** The tokenizer can give several words at one position (the variants of a JSON escape). Today each is a term of the phrase at that offset (`PhraseQuery::new_with_offset`). The store's match keeps the list of (offset, word) as it is.
- Piece numbers are `u64`.
- Every document read in another segment can be dead: sound (1.5). An answer is checked by the collector.
- The memory of one search is one cell for each segment, not one lock. What a search keeps is reserved in the reader budget (6.7).
- No `pointed_owner`: the pieces of every match in a cut text are looked up (one read of `o_in`). **Not measured** without it.
- **Timed for this shape in the bench** (F59): phrase kinds at 0.06 to 1.38 times today for the list, 0.05 to 1.58 for the count. The store's search is not timed.

### 6.4 `contains` and `prefix` with one word: `Within`

Not the bench's `Inside` as it is: that one has `.*letters.*` for every query (`join.rs`, `Inside::new`), so `prefix("fund")` would find `refund`.

- The pattern is the one `contains::query` makes today for one word: letters before only for `contains`, letters after for both, none for a word that no longer word can hold (`closed`).
- For each text field: one walk of the word list of the text field with the automaton of that pattern. A word that matches gives its list there, and one look-up gives its list in the words field. The words that only the words field of the segment has are kept by the reader (6.7) and tested with the same automaton.
- **Timed for the walk in the bench** (F59, `contains` only): 0.84 to 1.00 times today. `prefix`: not in the bench.

### 6.5 `contains` and `prefix` with several words (gate 5)

Not in the bench. The design: the phrase search with a pattern at each (offset, word).
- For a field of a segment, a pattern is opened to the words of that field's word list that match it. Then the match with positions is the one of A, with a union of lists at a place. A, B, C and D take (span, start positions) from it. C opens the patterns on the word lists of `x_in` / `x_out`; D on the words fields too.
- **The limit, as Tantivy counts it** (0.27, `regex_phrase_weight.rs`, `phrase_scorer`): the patterns are opened in their order; the words of ALL patterns of one field query are summed, a pattern that comes twice counts twice; over `MAX_WORDS` (16,384): `InvalidQuery` with today's text; a pattern with no word ends the field with no answer before a later pattern is counted. The store counts the same way for each field it opens the patterns on.
- With pieces a word list of a segment can be shorter than today's, so the limit can stop a query less often than today, never more often. `inside_a_word_limit` must still pass.
- Until gate 5: the scan search.

### 6.6 The scan search: exact, slow, the reference

For one part of a text condition and one text field:
- today's query on the own text of the spans, OR
- **every span that has a pointer in that field** (`r_in` has a value), with no filter by words: its whole text is built (5.1), put into a small index in memory with today's schema and analyzer, and **today's query** is run on it (`PhraseQuery`, `RegexQuery`, `RegexPhraseQuery`, as `build` makes them today).

So the rule of a match is today's code, for every mode. A pointer-only text `refund policy` is found by `contains("fund pol")` and by `prefix("ref")`, and not by `prefix("fund")`.

Three uses: (1) the search of gates 3b and 3c; (2) the reference of the fast search in the model test (`testing::SCAN_SEARCH`): the same store, the same queries, the same answers; (3) the way out for a target segment when the reader budget has no room (6.7). It reads a stored span for each span with a pointer: counted (`testing::WORK`).

One limit of the reference: the word limit of 6.5 is per segment today; a small index in memory has fewer words. A query that is refused for the limit is compared by its error, not by its answer.

### 6.7 The reader state of a segment, and its budget

| Part | Made from | Bytes |
|---|---|---|
| The range of the numbers its spans own | **one pass over `p_in`, `p_out`: the smallest start and the largest END of a run** (a column value is a coded run, `cut::runs`; the header's largest value is not the largest end) | 16 |
| Are its own numbers in the order of its documents | the same pass | 1 |
| The range of the numbers its spans point to | the first and the last term of `r_piece` | 16 |
| Has W, has stitches, for each text field | "the word list is not empty" | 4 |
| The pieces its spans point to: one bit for each number of that range | one walk of the word list of `r_piece` | the range / 8: known before it is made. **Measured** in the bench: 15 to 131 KB for a data set (F57) |
| The words that only its words field has, for each text field | one look-up for each word of the words field | Not known before it is made; at most the bytes of the word list of the words field. **Measured** in the bench: 0 to 0.19% of raw (`results/pieces-1f-rough-words-<data>.json`) |

- **A function of one segment**, made when a text query first needs the part. Nothing is done at a commit or in `on_commit`.

**The budget: 64 MB for a store** (a constant; an option when someone needs it). **It is a count of bytes that are reserved, not a list of what a cache holds.**

1. **Reserve first.** Before a part is made, its bytes are reserved in one counter of the store. For the bits the size is known. For the words list the largest size it can have is reserved; what is not used is given back when it is made.
2. **A part is counted until the last holder lets go.** The cache holds it, and each running query that uses it holds it. When the cache drops a part that a query still holds, its bytes stay counted until that query ends. So the counter is never under the bytes that are alive.
3. **What a search keeps for itself** (the owners and the stitch matches of the segments Y, 6.3) is reserved in the same counter: at most 16 MB for a search; over it, the entries of that search used longest ago go and are made again when asked for.
4. **When a reservation does not fit**: first the parts that no query holds go, the one used longest ago first. Still no room: **the query does not wait and makes nothing. It answers for its target segment X with the scan search** (6.6): every span of X with a pointer, its whole text through the resolver. This is so when the part that does not fit is of X, and when it is of a source segment Y: a scan of Y would not give the answers of X.
5. **Two searches at once.** Q1 holds the state of A. Q2 needs B and the counter has no room that it can free: Q2 scans its target, exact and slow; Q1 is not touched. When Q1 ends, its bytes go back. Two queries that want the same part at the same time: one makes it, the other waits for that one cell (as `OnceLock` in `ShortWeight::segs`) and reserves nothing twice.
6. The scan search reserves too: the text of one span at a time, and the resolver of 5.1 with its 4 MB. When that does not fit, the scan waits until running queries let go. It holds nothing while it waits, so two scans cannot block each other. A text larger than the whole budget goes alone when the counter is at 0 (as one batch larger than the queue does in `Store::submit`). No query ever gives a part of the answer.

- **What it costs to make: OPEN.** To measure on the 10 M store: the first phrase after a merge.
- **Deleted documents**: the state counts them. A bit can say "maybe": time, never an answer.
- **The owner of a piece by its number** (D of 6.3): numbers in order: a binary search in the column. Not in order: among the spans of the trace of the span that is tested (the term `trace_id`, then `p_in` / `p_out`), once for each trace of a search. A text that an `upsert` keeps puts old numbers into a new document, so the common pattern of 4.3 gives such segments. **Not measured.**
- **Read-only stores and the S3 reader**: the same state and the same budget, from the files of the segment. On S3 a walk of a word list is a range read: **not measured**.

### 6.8 Lists, aggregates

- **Lists that stop early** (D36): the same collector. The answer of a segment needs the stitches and the plain matches of the segments Y: with segments in time order, its neighbours. Kept for the search.
- **Aggregates with a text filter**: `GroupSum` over the same query; on the search threads each segment has its own cell.
- A text condition never goes into `delete_query` (no searcher there). Today none does.
- An export with a text filter keeps the whole searcher (the query holds it).

## 7. Crash safety

- **Every commit is an ordinary commit of whole records.** A rebuild is a part of it: its delete and its adds are in the same Tantivy commit of the span index as the other writes of the commit.
- **A crash in the middle of a rebuild, or anywhere before the span commit**: the span index is at the commit before (`remove_unfinished` deletes the files of what was not committed). If the traces commit was made, `open` takes it back (`repair`: `trace_seq > span_seq`). Then the replay.
- **The log** keeps whole spans, masked. A replay sends each record through `prepare_spans` and `apply`, in the order of the log, with references into the log files (3.8); then `open` commits, with its rebuilds.
- **Claim: after a replay I1 to I3 hold and every text reads back equal. Owners and numbers can differ from the run that crashed.** At the last commit C the invariants hold. Nothing of the crashed run after C is in the index. The replay starts with no table. Each write is then a new span (a SINCE table), or an `upsert` that row 2 of 3.7 proves from the last commit or marks dirty; the rebuild of a dirty hour gives a correct hour from any correct start. So the result is a correct store.
- **`next_piece`** is in the payload of every commit of both indexes (`payload`); `open` reads it from the span index (`span_sizes`). The numbers the crashed run gave after C were never committed.
- **A span that is acknowledged is in the log** from `submit` on, as today (with `Durability::None`: not; what is not committed is lost, as today, and the spool goes).
- **An error or a panic in a rebuild**: an error fails the commit before the traces commit; the store then refuses every write (`Shared::failed`). A panic is caught by the guard of the writer loop (`Panicked` in `Writer::run`), which wakes the callers. Both need a test of their own: today's test hook panics in `apply` only.
- **The commit points that `on_commit` gets, the read-only stores and S3**: every commit has one `wal_seq` in both indexes, as today. No new rule.

## 8. Privacy and masking

**Masking (D77).** `Mask::span` runs in `Store::add` before the log record and before the cut. The pieces, the hashes, W, the stitches, the stored previews, the log records and the spool hold masked text. No new write path: a span that a rebuild reads back from the log is the masked span.

**Deletes: the scope is today's scope, no wider and no narrower.**

| Place | Today (`Store::purge_deleted`, `store/delete.rs`) | With pieces |
|---|---|---|
| The local files of the store | After `purge_deleted` returns `segments_with_deleted` 0, no file holds a document deleted before the call. Three limits: files are unlinked, not overwritten; a read-only store in another process and a running query hold old files for a moment; copies outside the folder are not touched | **The same.** Every piece, pointer, stitch, word of W and stored preview is a field of a span document of one trace, in the same segment files. A piece is never shared between two traces |
| The write log | A log file goes at the first commit that holds all its records; `purge_deleted` commits first | The same |
| The spool (`Durability::None`, a store with pieces) | | **One new file kind**, with the rule of the write log: it holds the spans that are not committed, it goes at the commit, and `open` empties its folder. `purge_deleted` commits first, so no spool file holds a span deleted before the call |
| Objects on S3 | Old objects stay until no kept manifest names them and `gc_grace` has passed (30 minutes by default; `crates/s3/src/writer.rs`, `gc`) | The same. The spool is never uploaded (it is not a file of an index) |
| The block cache of an S3 reader (`crates/s3/src/reader.rs`) | Old blocks stay until they are the ones used longest ago | The same |
| The memory of the writer | | The tables: hashes and numbers, no text. References: places in files. Both go with a delete of the trace |
| The memory of a reader | | The words of a segment (6.7): they go with the segment |

**Pieces add no place where the text of a deleted user can stay after a purge.** The proof is the test that reads every local file: `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`), with pieces on and the cases of 12.3, also with `Durability::None` (the spool folder is read too). It says nothing about S3 and reader caches, with or without pieces.

An old version that an `upsert` replaced, and the old documents of a rebuild, stay in their segments as dead documents until a merge or a purge, as a replaced span does today.

## 9. The switch

- **`Options::pieces: bool`, default false, per open.** It says if this writer makes pointers. Not a part of the file format (D69). The value can change between two opens.
- **`next_piece > 0` says "this store has pieces".** Then reads, searches and the rules of 3.7 handle them, with the option on or off. Off: no new span is cut, nothing is hashed, and a rebuild writes every span of the hour whole. A store that has pieces or makes them keeps references, and with `Durability::None` a spool.
- **`testing::CUT_TEXTS` and `MAGPIE_TESTING_CUT_TEXTS` go away in gate 3b.** The library reads no environment variable. `magpie-stress` gets `--pieces` and gives it to its children; `bench/magpie/run.sh` gets `PIECES=1`; Node and Python have the option (`bindings/node/src/lib.rs`, `bindings/python/src/lib.rs`); the server gets a flag `--pieces`.
- **The whole test suites with every store making pointers**: a cargo feature `pieces-default` that makes `Options::default().pieces` true. **A release must refuse it**: the two release workflows (`node-release.yml`, `python-release.yml`) and the publish check of the crate get a step that fails when the built library says the feature is on; `ci.yml` has a job that proves the step fails with the feature. (As `planted-bugs` in `crates/server/Cargo.toml`: never in a release.) Gate 1.

## 10. S3 mode and read-only stores

- The new fields are in the same segment files. The manifest, the lease, the cleanup and the upload (D61 to D65) do not change.
- A read-only store (D26, `Follow`, `Pinned`) sees both indexes at one commit. Every commit is an ordinary one, so the two checks of "the same `wal_seq`" (`Commits::note`, `Follow`) mean what they mean today.
- A read of one span can read ranges of other segments; a phrase reads the lists of `r_piece` and of the stitches. On a cold store that is more requests: **not measured**.
- A rebuild reads from the writer's local disk.

## 11. Memory: every bound

| What | The bound | When it is reached |
|---|---|---|
| The write path | Today's (3.10), plus the rows below | |
| The table of a trace | 65,536 entries and 65,536 stitched seams (about 2.5 MB and 2 MB, **estimate**). Hard, also inside one batch | It stops learning: later pieces are own. Nothing is removed |
| The tables of the traces of one commit | under 15% of the own text of the commit (3.10) | A commit |
| All tables in the cache | A piece and a stitch count as an eighth of a span against `trace_cache_spans` (500,000) in `FactCache` | The trace used longest ago leaves the cache, with its facts and tables |
| The piece part of a span fact | about 32 bytes for each cut text, 16 for each first stitch (**estimate**) | Goes with the fact |
| A reference | 24 bytes for each pending span | Goes at the commit |
| A rebuild | one span whole; the resolver: 16 bytes for each own run of the hour and a cache of 32 MB; the new table | One rebuild at a time, on the writer thread |
| The reader state of a store, with what running queries hold and what is being made | 64 MB, by reservation (6.7) | The target segment is scanned; a scan waits |
| What one search keeps | 16 MB, inside the 64 MB | Its oldest entries go and are made again |
| The resolver of a read | 4 MB for a call; 64 MB for an export | The pieces used longest ago go; they are read again |
| The spool (disk, not memory) | the JSON of the writes that are not committed | Gone at the commit |

A bound that is reached costs time or space, never an answer and never knowledge that a later `upsert` needs: a table that stopped learning still says which numbers have no pointer (3.4).

## 12. The tests that make it done

### 12.1 The model test (`crates/core/tests/model.rs`)

The reference of the answers (`matches`, `phrase_in`, `State`) knows nothing of pieces and does not change. With `pieces` on every answer must be the answer of today. After every commit and every reopen:

1. **Texts**: `get_trace`, `get_span` and `export` against `State`.
2. **I1, I2, I3** from a test-only list of the index (`testing::pieces_of`: for every live span and text field the recipe, the own run, the slots with a stitch, the words of W; made by reading the index, not the table).
3. **The fast search against the scan search** (from gate 4): each text query of the case two times on the same store, the same answers.
4. **Floors**: a store that makes no pointer passes 1 to 3. A seed fails under a floor of: pointer pieces, stitches, hard cases of each row of 3.7, rebuilds, spans read back from the log, trace hours made plain, and from gate 3c texts kept.
5. **A forced rebuild changes nothing** (from gate 3a): in seeds of their own a test hook marks hours dirty at random; the answers, the texts, the summaries, the saved sums and the session rows are those of the reference.

The shapes the generator must make, with a count printed and a floor:
- a text that starts with an earlier text of the trace; the same block twice in one text; the input of one span as the output of another; a run of repeats under 512 bytes;
- a pointer text whose W is empty; a text of pointers only;
- a phrase inside an own run, inside a pointer piece, over a glued pair, over a seam with its stitch in this span and in an earlier span, over a gap, of 10 positions or more over two seams;
- an `upsert` with the same input and a new output (the parent pattern); with a changed text that nothing points to; with a changed text that a span points to; with its pieces in a new order; in another hour, earlier and later;
- an output that grows over several commits, with and without a span that quotes it;
- an `upsert` of the span with the first stitch, with and without the seam in the new text;
- two versions of a span in one commit; a pointer, another trace and the owner's update in one batch; `upsert(s, hour 1)` then `write(s, hour 0)`, and the other order;
- a span id written twice with `write`, then a rebuild of its hour, then an `upsert` of the id; the same in a PLAIN hour, many times;
- `delete_trace` and then new spans of the trace in one commit;
- a trace over two hours with the same text in both; a drop that cuts it; negative times;
- a reopen between an owner and its pointers; after a reopen an `upsert` of a span that nothing points to (no rebuild) and of one that is pointed to (a rebuild); a reopen with the option off, then upserts;
- each durability (`None`: the spool); one batch larger than `max_queued_bytes` with a hard case in it;
- big traces (`testing::BIG_TRACE_SPANS` at 1, 6, 256); `indexing_threads` 4; a small table limit (`testing::TABLE_LIMIT`); a small trace cache, so that a trace leaves it while it is updated;
- merges that change the order of the documents; dead owners with no merge;
- pair scripts, Han and JSON escapes next to a cut.

### 12.2 The tests the reviews asked for, by name

| Test | Where | What it does |
|---|---|---|
| `upsert_then_write_in_two_hours` | `tests/pieces.rs` | Finding N1: one committed (t, s); `upsert(s, hour 1)`, `write(s, hour 0)`; and the other order; each with no hard case and with one (a span points to the old piece). The documents (how many of each id), the summary, the saved sums, the session row; after the commit, after a crash and a replay, after a purge |
| `a_batch_with_a_pointer_another_trace_and_an_owner_update` | `magpie-stress crash`, and a child-process test as `crash_between_the_two_commits` | Finding 1 of the first review, killed between the two commits (`ABORT_BETWEEN_COMMITS`). After the reopen: spans, summaries, saved sums, sessions, a read-only open, and the commit points that `on_commit` got before the kill. Again with two dirty hours in one batch |
| `two_copies_of_one_span_id_survive_a_rebuild` | `tests/pieces.rs` | The two documents, all their fields, the sums, the owned pieces; after a reopen; after a purge |
| `plain_is_the_end` | `tests/pieces.rs` | Finding N4: two hard updates make an hour PLAIN; then many times `write` a copy of an id, commit, `upsert` it. "Trace hours rebuilt" does not move. Then the trace leaves the cache and comes back: the bound of 3.7 |
| `an_upsert_after_the_table_is_full_or_gone` | `tests/pieces.rs` | A small table limit: an owner and a pointer, then many pieces, then the owner again unchanged, and changed. Also with a reopen in place of the limit. I1 and the exact text of the pointer span |
| `a_stitch_in_a_segment_that_owns_nothing` | `tests/pieces.rs`, both searches | Finding N2: segment O owns A and B in two documents; segment S has a span of pointers only with the first stitch; segment X has another. `phrase("left right")` finds both. Then with the old versions deleted, after a merge, and with the budget so small that X is scanned |
| `error_heavy_batches`, `one_oversized_batch_and_a_rebuild`, `a_replay_with_a_rebuild` | `tests/pieces.rs` | Finding N3: counts of the writer (`testing::WORK`: references, spans read back, the largest span in a rebuild), never a footprint and never a time. 128 spans with 64 KB of error text; one batch over `max_queued_bytes` with a dirty hour; the same log reopened before its commit |
| `a_trace_of_100000_spans_work_count` | `magpie-stress bigtrace-work` | Finding N6: one rebuild of one hour of 100,000 spans. Gate 3a (every piece own): column visits and documents read are the documents; no owner is read. Gate 3b: with a resolver cache of a few KB: owner documents read are at most the pointer runs; column visits are the documents, once |
| `two_searches_under_one_budget`, `a_source_segment_over_the_budget` | `tests/pieces.rs` | Finding N7: a small budget (`testing::STATE_BUDGET`); two searches held on two segments by a test hook: the reserved bytes never pass the budget and both answers are right. Y alone over the budget while X fits: the answers of X are those of the scan |
| `a_filtered_export_needs_an_owner_it_does_not_match` | `tests/export.rs` | An export with a filter that matches a pointer span and not its owner; the owner in a segment with no matching row; the owner with a later start than the pointer. The lines are the lines of a store that cut nothing |
| `pointer_only_refund_policy` | `tests/pieces.rs`, both searches | `contains("fund pol")` and `prefix("ref")` find it; `prefix("fund")` does not |
| `escape_variants_at_one_position` | `tests/pieces.rs`, both searches | A query with a JSON escape against today's query on a store that cut nothing |
| `an_own_only_text_in_a_new_order` | `tests/pieces.rs` | I3 at once; then a span that names the pieces; phrases over the border |
| `a_long_live_run_and_a_dead_run_with_a_larger_start` | `tests/pieces.rs` | With a pointer to the end of the long run in another segment |
| `many_segments_under_one_budget` | `tests/pieces.rs` | Many segments, one after the other, a small budget: every answer is right |
| `one_batch_over_the_table_limit` | `tests/pieces.rs` | One batch with more pieces than the limit; then upserts of spans from before and after the stop place |
| `fifty_rows_with_an_own_han_start_and_a_pointer` | `tests/previews.rs` | 50 stored documents read for the page. Also a pointer that starts at character 199, 200 and 201 |
| `the_limit_counts_all_patterns` | `tests/pieces.rs` | Patterns that are under the limit one by one and over it together; a pattern twice; an empty pattern before a large one |
| `an_equal_hash_is_not_an_equal_piece` | `tests/pieces.rs` | The hook: in one batch two pieces; over two batches the written-down behaviour; unequal lengths: two pieces. The same for the hash of a text: the written-down behaviour of 3.6 |
| `piece_numbers_above_u32`, `piece_numbers_at_the_56_bit_limit` | `tests/pieces.rs` | A store whose `next_piece` starts above `u32::MAX` (a test hook): writes, reads, every search kind. And just under 2^56: the next long text is written whole, and reads back |
| `a_panic_in_a_rebuild`, `a_read_error_in_a_rebuild` | `tests/pieces.rs` | A caller that waits for room is woken; the store refuses writes; a reopen replays and is correct |
| `a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam` | gate 1, as in version 4 | |
| `a_release_refuses_the_test_feature` | CI, gate 1 | |

### 12.3 Privacy and masking

`the_bytes_are_gone_after_a_purge` with `pieces` on, for each durability. The secret is: in an own piece; in a piece that other spans point to; at a cut; in a piece of an old version that an `upsert` replaced; in a document that a rebuild wrote again and its old copy; a word only in W; a word only in a stitch; in a stored preview; in a span that was in the spool when the delete came. After the delete, `purge_deleted` returns `segments_with_deleted` 0, and the folders of the log and of the spool are read too.

`nothing_private_reaches_the_store` (`tests/mask.rs`) with `pieces` on: the same places, and the spool. The planted bugs of `results/planted-bugs-anu46.jsonl` again, and one new: the cut runs before the mask.

### 12.4 The others

`testdata/query-examples.json` through Node, Python and the server with `pieces` on. `bench/magpie/run.sh dev zstd9-b1048576` and `... live` with `PIECES=1`. `tests/previews.rs`, `tests/export.rs`. `magpie-stress crash --pieces` (disk, os, `--big-from 2`), with kill points of its own inside a rebuild (after its delete; between two of its adds) so that a long commit does not hide them; `bigtrace`, `bigtrace-work`. S3: `S3_TESTS=require cargo test --release -p magpie-server --test s3` with `pieces` on, and `s3-planted.sh`.

## 13. The build order: eight gates

After each gate every test is green, `Options::pieces` is off by default, and **a store with pieces on is correct**. Planted bugs go into `results/planted-bugs-anu72-step3.jsonl`; after a change of the generator, plant them again. A timed run is on a quiet machine, on AC power, back to back.

Gates 1 and 2 are the text of version 4 (another agent builds them). Gate 3 of version 4 is now three gates: 3a, 3b, 3c.

### Gate 1. Schema 11 and helpers. No pointer, no change of behaviour

- **Built**: schema 11 (four fields). The gap of 64, the guard, the size limit as its own number. The hash of a piece and of a text, with the hook. `testing::pieces_of`. The feature `pieces-default` and the release check. A unit test that a value given as tokens keeps its positions in a store field.
- **Tests**: all of today's, with the test switch off and on. `a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam` (on hand-made documents), `a_release_refuses_the_test_feature`.
- **Planted bugs**: the guard counts positions that are not distinct; the guard allows 64; the size limit follows the gap; the hash has no length; the hash has no hour.
- **Measured**: the store bytes of `small` and `heavy` against `main` (the four empty fields). Timed: `bench/magpie/run.sh small zstd9-b1048576` against `main`.
- **Stop rule**: a load or a query more than 5% slower, or a store more than 0.1 point larger.

### Gate 2. The scan search, every piece still own

- **Built**: the scan search (6.6), behind `testing::SCAN_SEARCH`. With the switch on EVERY span with a cut text is a candidate, so the scan answers alone. Step 2's test switch still makes the cut texts.
- **Tests**: every text query of the model test two times, today's search and the scan search: the same answers, for each mode and for `errorText`. `pointer_only_refund_policy` and `escape_variants_at_one_position` in their form with no pointer.
- **Planted bugs**: the scan drops the end bytes; it joins two values with a space; it takes the analyzer of the field for the query; `prefix` is run as `contains`; a candidate is left out when a query word is not in its word list.
- **Measured**: nothing timed. The count of stored spans read.
- **Stop rule**: one answer that differs from today's: stop.

### Gate 3a. The dirty mark, the read-back and the rebuild, with every piece still own

No pointer yet: step 2's test switch still makes the cut texts, and every piece is own. This gate builds the machine of 3.7 and 3.8 and proves it alone: **a forced rebuild must give the same store.**

- **Built**: the byte range and the checksum of each span in a log record; `Wal::append` gives the place; the reference on each pending span; the read-back of one span; the spool for `Durability::None`. The dirty set of a pending trace, and "a write to a dirty hour is not given to the index". The rebuild in `commit_inner` (3.7, steps 1 to 4) with every piece own: the final documents from the facts of the whole trace, one delete of the trace and hour, the adds. A test hook (`testing::DIRTY`) that marks hours dirty: all of them, or by a seed. The counts of 3.7 and 5.1. The guard of the 56 bits.
- **Tests**: check 5 of 12.1 (a forced rebuild changes nothing), with the switch on and off. `upsert_then_write_in_two_hours` (the hard case by the hook). `two_copies_of_one_span_id_survive_a_rebuild`. `error_heavy_batches`, `one_oversized_batch_and_a_rebuild`, `a_replay_with_a_rebuild`. `a_panic_in_a_rebuild`, `a_read_error_in_a_rebuild`. `a_trace_of_100000_spans_work_count` (no owner). The crash test with forced rebuilds and its new kill points, for each durability. `the_bytes_are_gone_after_a_purge` and `nothing_private_reaches_the_store` with forced rebuilds and the spool. Export of a store with forced rebuilds: the same bytes as without.
- **Planted bugs**:

| # | Bug | Caught by |
|---|---|---|
| 1 | A rebuild reads one document for each span id | `two_copies_of_one_span_id_survive_a_rebuild` |
| 2 | A rebuild leaves out the pending spans of the hour | model, check 5 |
| 3 | A rebuild adds a committed document whose span id is in `replaced` | `upsert_then_write_in_two_hours`; model |
| 4 | The delete of a rebuild is given after its adds | model, check 5 |
| 5 | The delete of a rebuild has no hour (it kills the trace) | `upsert_then_write_in_two_hours` (the document of hour 1) |
| 6 | A rebuild moves the saved sums, the summary or a session row | model (sums) |
| 7 | A rebuild counts its documents in `Writer::spans` or `text_bytes` | a test of the commit payload |
| 8 | A write to a dirty hour is also given to the index and not deleted (the delete is given at the mark) | model, check 5: a span two times |
| 9 | A reference points to the record, not to the span: the first span of the batch is read for each | `one_oversized_batch_and_a_rebuild` |
| 10 | The checksum of a span read back is not checked | a test that flips a byte in the log file |
| 11 | A span read back is masked again, or its cost is settled again | `tests/mask.rs`, a test of the cost with a changed price table |
| 12 | With `Durability::None` no spool is written | model with that durability |
| 13 | The spool is replayed at `open` | a crash test with `Durability::None` |
| 14 | The log file of a commit is deleted before the rebuild reads it | model, any durability |
| 15 | After a `delete_trace` a rebuild adds the committed documents again | model |
| 16 | A run number wraps at 2^56 | `piece_numbers_at_the_56_bit_limit` |

- **Measured**: timed against `main`, the switch on and off, with no forced rebuild: the load of `small` and `heavy` (the reference and the per-span coding of the record), and `bench/import/run.sh` with `Durability::None` (the spool). Counted: `magpie-scale segments` after an import, with no rebuild (must be as today) and with rebuilds forced for one trace in a hundred ("segments that cover one moment"); the work count of 100,000 spans; the time of one rebuild of 100,000 spans (a rough clock: for the direction only).
- **Stop rules**: a store after a forced rebuild that differs from the store without: stop. A load more than 5% slower with no rebuild, or an import with the spool more than 10% slower: 3.8 (a) or (b) on paper before gate 3b. "Segments that cover one moment" above 1.0 with no rebuild: stop.

### Gate 3b. Pointers, with the conservative rule, the reads, the stored preview, the scan search

- **Built**: `Options::pieces` is real; the test switch and the variable go. The table (3.4). The plan of a span in `apply` (3.5): pointers, the copy rule, W, the stitches. **The conservative rule: no text is kept; every replaced text is lost; every doubt is dirty** (3.7, rows 1 to 3). PLAIN. The resolver (5.1) and every read through it (5.2). The stored preview (5.3). The search: today's query on the own text OR the scan search over the spans with a pointer.
- **Tests**: 12.1 (checks 1, 2, 4, 5), every test of 12.2 that needs no fast search and no kept text, 12.3, 12.4.
- **Planted bugs**:

| # | Bug | Caught by |
|---|---|---|
| 1 | A replaced text that a span points to gets fresh numbers and its hour is not dirty | model, I1 |
| 2 | POINTED is not set for a pointer of the same commit | model, I1 |
| 3 | RELIED is not set | model, I3 |
| 4 | A span that moves to another hour leaves its old hour clean | model, with a drop |
| 5 | The table outlives `delete_trace` | model |
| 6 | An `upsert` on a miss is taken as a new span | model with a reopen; crash test |
| 7 | On a miss the look in the word list of `r_piece` is left out | model with a reopen, I1 |
| 8 | On a miss an old version with a pointer is not dirty | model with a reopen, I3 |
| 9 | A missing entry below the stop place is taken as "no pointer" | `an_upsert_after_the_table_is_full_or_gone` |
| 10 | The table grows over its limit inside one batch | `one_batch_over_the_table_limit` |
| 11 | A new text points to a piece of the version it replaces | `an_own_only_text_in_a_new_order`; model, I1 |
| 12 | The table of an hour is kept when the hour gets dirty | model, I1 |
| 13 | A PLAIN hour makes a pointer | `plain_is_the_end` (the counter moves) |
| 14 | An `upsert` of a span id with two copies checks one copy | model |
| 15 | No gap between two own runs | model (a phrase over a gap) |
| 16 | W has all words, or only those of the first pointer | model, I2 |
| 17 | A span that owns the second piece of a seam makes no stitch when one is in the table | model, I3 |
| 18 | The seam rule is skipped for a text with no pointer | model, I3 |
| 19 | A read takes a deleted document as the owner | model, after an `upsert` with no merge |
| 20 | The resolver visits the columns of the trace for each text | `a_trace_of_100000_spans_work_count` |
| 21 | The export drops an owner segment that has no matching row, or one that starts later | `a_filtered_export_needs_an_owner_it_does_not_match` |
| 22 | The preview is stored only when the text starts with a pointer; the limit is counted in bytes | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| 23 | A table hit in the same batch does not compare bytes | `an_equal_hash_is_not_an_equal_piece` |
| 24 | With the option off, a rebuild makes pointers | a test of its own |
| 25 | `r_in` is left out for a text with a pointer to the span itself | model, texts |

- **Measured**: the store bytes of all seven data sets from a real store, by field (`disk::parts`): the stored previews, no recipe for an own text, the cost of no rule 2. **The counts of 4.3 with no kept text** (the upper end of the rebuild rule). `magpie-scale segments` after the live scenario and after an import. Stored documents read, column visits and MB unpacked for `get_span` and for the page of 50. Timed, pieces on against off: the load of `small`, `heavy`, `real-lmcache`, and the peak memory of each (`phys_footprint`).
- **Stop rules**: a text that does not read back, or an answer that differs: stop. A load (with no `upsert`) more than 20% slower or peak memory more than 25% up: find the cause before gate 3c. A store larger than today on a data set where the bench is smaller: find the cause. The stored previews: 5.3.

### Gate 3c. A text that did not change keeps its part

- **Built**: 3.6, and "texts kept" in the counts.
- **Tests**: the model shapes of 12.1 with their floors (texts kept; the cases of the table in 3.6 where it does not apply). `an_equal_hash_is_not_an_equal_piece` for the hash of a text.
- **Planted bugs**: a text is kept when only its entries agree (no hash of the text): a test with two texts that differ in a copy; a text is kept with two live copies; a text is kept over an hour line; a text is kept when its facts came from the index; a kept text gets only its numbers and not its values, its W or its stitches again; the seams the span made first are not taken out of `stitched` before the plan (the stitch is lost): model, I3; a text is kept after its hour was rebuilt, with the numbers from before.
- **Measured**: the counts of 4.3 again, in the live scenario, `updates`, `soak`, a restart, a second import. Timed: the live scenario and `updates`, pieces on against off.
- **Stop rule**: 4.3.

### Gate 4. The fast search (after findings N2 and N7)

- **Built**: the reader state and its budget by reservation (6.7). `Word`, `PiecePhrase` (A, B, C, D; the source segments of C by owned OR pointer ranges), `Within`. The text condition last.
- **Tests**: check 3 of 12.1 on every seed: the fast and the scan search on the same store and the same queries. `a_stitch_in_a_segment_that_owns_nothing`, `two_searches_under_one_budget`, `a_source_segment_over_the_budget`, and the rest of 12.2. Stores with: pointer texts with an empty W, dead owners, merges that change the order, a filter that picks few spans next to the text.
- **Planted bugs**: the 15 of step 1f and the 31 of step 1e where their rule is in the store's code. New: the source segments of C are chosen by owned numbers only; a dead document is given as an answer; the state of a merged segment says "in order" when it is not; the largest end of a run is taken from the column header; the bits of a new segment are not made; `Within` has letters before a `prefix`; two words at one position are joined into one requirement; a piece number is cut to 32 bits; a part that does not fit is dropped with no scan; Y is scanned in place of X; a part that the cache dropped is no longer counted while a query holds it; two queries make one part two times and count it once.
- **Measured (timed)**: the kinds of F59 on a store, with segments in time order; each kind inside an AND with a trace id and with a time range of one hour; a count on the search threads; the first phrase after a merge on the 10 M store; the segments not in order after the live scenario; how often a query falls to the scan.
- **Stop rule**: a kind more than 3 times today on real data: the option stays off where search matters, and a FINDINGS section says why. A phrase with a trace id more than 3 times today: design the search that tests the spans the filter gives, on paper first.

### Gate 5. `contains` and `prefix` with several words

- **Built**: 6.5. The scan search stays the way for these queries until this gate is proved, and stays as the reference after it.
- **Tests**: `INSIDE_KINDS` with pointers against the scan search; `inside_a_word_limit`; `the_limit_counts_all_patterns`; a prefix that must not match; escape variants at one position.
- **Planted bugs**: the patterns are not opened on the stitch fields; the limit is counted for each pattern alone; a pattern that comes twice counts once; the first pattern is a whole word in a stitch.
- **Measured (timed)**: the kinds against today's `RegexPhraseQuery` on the seven data sets.
- **Stop rule**: as gate 4.

### Gate 6. Times, memory, and the default

The first checks of a big trace, of an import and of the segments are in gates 3a and 3b, not here. Before the option can be the default, timed with `pieces` on against off, the same build, back to back: the load of all seven data sets and the live scenario; Q1 to Q8, Q12 to Q23 and every kind of gates 4 and 5 on a store; the page of 50 with previews, `get_span`, `get_trace`, `export`; an `upsert` load (a parent, its children, the parent again) in one commit and over several; a restart in the middle of a load, with the bytes lost to it; `bench/import/run.sh` two times; a 10 M span run of `magpie-scale` (`segments`, `delete --user user_0`, `retention`); `magpie-stress bigtrace`; peak memory of each load.

**Stop rules**: a load more than 20% slower on `real-wildchat`; a word search more than 1.2 times today's; any search kind more than 3 times today's on real data; peak memory of a load more than 25% up; "segments that cover one moment" above 1.0 on a 10 M store. Each one: the option stays off, and a FINDINGS section says why. Then FINDINGS, PLAN, PRODUCT, MARKET and `architecture.py`.

**After the default, one thing at a time, each measured in the bench first**: rule 2 of the cut; the copy rule by cost; one words list for a span (section 14).

## 14. Risks

| # | Risk | What would settle it |
|---|---|---|
| 1 | **The rate and the size of rebuilds** in real traffic are not known. Before gate 3c the parent pattern is a rebuild each time; from 3c on it is not, but only while the trace is in the cache | The counts of 4.3 in gates 3b and 3c, with the stop rule and the two faster paths |
| 2 | **The spool with `Durability::None`**: each write is coded and written to a file; the import has that durability as its default | Gate 3a times the import. Over the stop rule: 3.8 (a) or (b), on paper first |
| 3 | **A phrase next to a filter that picks few spans**: `PiecePhrase` makes the whole answer of a segment first | Gate 4 times it. The text condition last ends it for whole segments |
| 4 | **A count or a sum on the search threads** | One cell for each segment (6.3). Gate 4 times it |
| 5 | **The writer thread** does the table, the values and a tokenizer pass for each text with a pointer | Gate 3b, the loads; a profile of `real-lmcache`. If it is the slow thread: the pass for W and the stitches on a helper thread |
| 6 | **A very big trace**: one rebuild writes every document of its hour, in one commit, on the writer thread; the callers wait when the queue is full | Gate 3a: the work count and a rough time of a rebuild of 100,000 spans. If it shows: faster path 1 of 4.3 |
| 7 | **A trace that leaves the cache and comes back** can be rebuilt each time it comes back with a hard `upsert` | `soak` with a small cache (gates 3b, 3c) |
| 8 | **Rebuilt documents land in the newest segment**: it then covers the time of the rebuilt hour | Gate 3a counts "segments that cover one moment" with rebuilds |
| 9 | **A commit with a large rebuild takes long**: the commit timer starts a commit, it does not end it; a crash test with long commits tests fewer kills | Kill points inside a rebuild (12.4); the commit time in `updates` |
| 10 | **Bytes lost at a miss** (a SINCE table) | Gate 6: the restart run and the second import |
| 11 | **A read of one span of a very big trace**: the map of the resolver visits the columns of every document of the trace and hour, for each call | Gate 3b counts column visits for `get_span` in a trace of 100,000 spans. If it is more than 2 times today's time: keep the map of a trace and hour in the reader, inside the budget of 6.7 |
| 11b | **The owner by number** where the numbers are not in order: kept texts make that common | Gate 4 counts such segments. Then a short sorted list of only the documents that break the order |
| 12 | **The scan search as the way out** of a full budget is very slow, and a scan can wait | Gate 4 counts how often. If it is ever used on real data: a larger budget, as an option |
| 13 | **The first phrase after a big merge** pays the reader state | 6.7: measure; make it after the reload |
| 14 | **`indexing_threads` above 1**: owner and pointer of one commit in two segments; the documents of a rebuild in two segments | The model test with 4 threads |
| 15 | **S3 cold reads** touch more ranges | Count requests on a cold reader on `real-lmcache` |
| 16 | **The stored previews** cost bytes on the data sets with few repeats | Gate 3b counts them (5.3) |
| 17 | **Hash identity**: a wrong text with a chance under 10^-17 for 10^12 full tables, if the assumption of 3.3 holds | Stated. A wider hash costs 16 bytes for each entry |
| 18 | **Positions are 32 bits.** With a gap of 64 a text needs 67 million gaps to run out | The writer makes no pointer in a text once its positions pass 2^31. A unit test with a small limit |

**The words fields** (5.1% of raw on `small`, 6.6% on `heavy`; about 1 byte for each (span, word) entry, **counted** in version 3 from `results/pieces-1f-<data>.json`). A search through the pieces in place of W was measured: too slow for common words (F51, F52). Two ideas, each to measure in the bench before anything is built: a run of pointers that adds more to W than it saves stays own (the copy rule by cost); one words list for a span, not one for each text field.

## 15. What is still open

| # | Open | Where it is settled |
|---|---|---|
| 1 | The cost of the reference and of the per-span coding of a record; the cost of the spool | Gate 3a |
| 2 | The time and the work of a rebuild of 100,000 spans; segments that cover one moment after rebuilds | Gate 3a |
| 3 | How often a write is a hard case, with no kept text and with it; rebuilds after an eviction and after a restart | Gates 3b, 3c (4.3) |
| 4 | The bytes of the stored previews | Gate 3b |
| 5 | The real store bytes without rule 2, with the gap of 64 and with no recipe for an own text | Gate 3b |
| 6 | Blocks unpacked and column visits for `get_span`; owner reads of an export | Gate 3b |
| 7 | The cost of the reader state of a merged segment; segments not in order; how often a query is scanned | Gate 4 |
| 8 | A phrase next to a filter; a count on the search threads | Gate 4 |
| 9 | `prefix`, and `contains` with several words: no time is measured anywhere | Gates 4, 5 |
| 10 | The count of a rare word (1.17 to 2.10 times today in the bench, F59) | Gate 4 |
| 11 | Bytes lost at a miss | Gate 6 |
| 12 | S3: requests of a cold reader | Gate 6 |
| 13 | A replay holds every record that is not committed in memory at once (`Wal::open`). That is today's code, and version 5 does not change it | Not in step 3 |
| 14 | `uncommitted_bytes` does not count error text, attributes or events (the review's example). That is today's count of what Tantivy holds, and version 5 does not change it | Not in step 3 |

## 16. Decisions for PLAN.md when this is built

- The three invariants are what "correct" means for pieces (1.5).
- Every piece decision is made on the writer thread when it takes the span, in the order of the log; the document goes to the index at once, with today's delete of an `upsert` (3.2).
- A hard case marks its trace and hour dirty; a dirty hour is rebuilt at the ordinary commit: one delete of the trace and hour, then every document of it again; not known means dirty; no commit is made inside a record (3.7).
- A rebuild reads the pending spans back from the write log by a reference to one span; with no log, from a spool (3.8).
- A changed text gets fresh numbers; a text that did not change keeps its part of the document; a piece never keeps a number on its own (3.6).
- The second rebuild of a trace and hour makes it PLAIN, and a PLAIN hour is never dirty again while its table lives (3.7).
- Identity of a piece and of a text is a 128-bit hash (with the length for a piece); bytes are compared when they are in memory (3.3).
- The gap is 64 positions; a part with 64 positions or more left out between two words is refused; the size limit stays 4,096 (2.3). This changes D80 and D82.
- A stored preview whenever a pointer starts inside the first 200 characters (5.3).
- One resolver of owners with a byte limit for every read and for the rebuild (5.1).
- The scan search is the reference of the fast search and the way out of a full reader budget; the budget counts what queries hold; the target segment is scanned, never a source (6.6, 6.7).
- `Options::pieces` is per open and not a part of the format; `next_piece > 0` turns the handling of pieces on (section 9).

## 17. What was run for this document

Scratch tests, debug build, never in a commit. No timed run.

**For version 5**, on the code of `5220396` (`cargo test -p magpiedb --test scratch_v5`; a copy: `/tmp/magpie-v5-scratch/scratch_v5.rs`):

| Test | What it does | Result |
|---|---|---|
| `the_log_holds_the_pending_spans_masked_and_with_their_cost` | A store with a mask rule (`email`) and no commit timer, for `Durability::Os`, `Disk` and `None`. One `upsert` of two spans (one with an e-mail address in its input and two cost parts and no cost), one `write`. Then, before any commit, the test reads the files of `wal/` with its own file handle | **Passed.** `Os` and `Disk`: two whole records (one for each call), good checksums; the first holds two spans and `replace: true`; the address is not in the bytes; the cost is the sum of its parts (0.75); one span parses alone from its own bytes. `None`: no record. After `commit`: no record in any of the three |
| `upsert_then_write_of_one_span_id_in_two_hours` | On the store of today: one committed (t, s); then `upsert(s, hour 1)` and `write(s, hour 0)` in one commit; and the other order | **Passed.** The upsert first: 2 live documents. The write first: 1 |
| `a_run_of_numbers_is_a_range_of_the_word_list` | An index with the store's schema and six `r_piece` terms; a range of the word list between two numbers | **Passed.** The range gives the terms inside the two numbers, in the order of the numbers, also above 2^40 |

**For version 4**, on the code of `cecfdc3` (a copy: `/tmp/magpie-v4-scratch/scratch_gap.rs`): a phrase and a regex phrase cross a gap only with as many left-out positions as the gap, for a gap of 4,096 and of 64; a delete of "the term `trace_id` and `started_at` in one hour" kills the document of the last commit and the one added before it in the same commit, and nothing else. **Both passed.**

**Run by the reviewer** (`/tmp/magpie-v4-review-scratch/check.rs`, on Tantivy alone): writes grouped by hour leave 1 document where the order of the log leaves 2; source segments chosen by owned numbers miss the one stitch; 128 spans with 64 KB of error text are 8 MB against a counter of 64 KB.

Not run: any timed benchmark; the product's test suites; anything of gates 3a to 6 (nothing of them is built).

## 18. Sources and limits

- **Measured**: F59 (bytes and times of step 1f), F58 (step 2 timed), F57, F48, F50 to F52, F54, F56; `results/pieces-1f-TABLES.md`, `results/pieces-1f-<data>.json`, `results/pieces-real-TABLES.md` section 7 (rule 2), `results/pieces-1d-TABLES.md` (documents read for a span); `docs/PLAN.md` D74 to D89.
- **The reviews**: of version 3 and of version 4 (2026-12-01, a second model); their file and line numbers are of `d14c920` and `cecfdc3`.
- **Read in the code**: `crates/core/src/wal.rs` (all: the record, `Wal::open`, `encode`, `append`, `committed`); `cut.rs`; `span.rs` (`schema`, `Fields::to_doc`, `number_pieces`, `text`, `text_start`, `from_doc`, `settle_cost`); `store.rs` (`Options`, `CommitInfo`, `PendingTrace`, `Facts`, `FactCache`, `testing`, `Prepared`, `Msg`, `Writer::number`, `apply`, `repair`, `forget`, `drop_old`, `finish_drop`, `finish_spans`, `commit_inner`, `run`, `payload`, `span_sizes`, `whole_hour`, `Store::open`, `record`, `submit`, `add`, `prepare_spans`, `create_index`); `store/delete.rs` (`purge_deleted` and its three limits, `ByNum`, `forget_nums`); `trace.rs` (`SpanFact`, `FactColumns`, `committed_facts`); `query.rs` (`search_query`, `get_trace`, `build`, `tokenize`, `time_range`, `trace_texts`, `stored_texts`, `run`); `contains.rs`; `export.rs` (`ParentOf`, `get_span`, `Export::open_segment`, `next_row`); `tokenizer.rs`; `merge.rs` (`CappedMerges::order`, `compute_merge_candidates`); `lib.rs` (`internals`); `crates/server/src/import.rs` (the order of an import), `crates/server/src/main.rs` (the default durability of the import); `crates/s3/src/writer.rs` (`gc`), `crates/s3/src/reader.rs` (the block cache); `bench/magpie/src/main.rs` (`live`, `to_span_v`); `bench/magpie/src/pieces.rs`, `pieces/stay.rs`, `pieces/one.rs`, `pieces/join.rs`.
- **Read in Tantivy 0.27.0**: `src/indexer/index_writer.rs` (`delete_query`: a delete is for documents of earlier commits and for documents added before it in the same commit; `prepare_commit`); `src/indexer/merger.rs`, `segment_manager.rs`, `segment_updater.rs` (the order of a merge); `src/collector/count_collector.rs`; `src/query/weight.rs`; `src/query/phrase_query/regex_phrase_weight.rs` (the limit); `src/postings/postings_writer.rs` (`POSITION_GAP`).
- **Not read again, taken from version 2**: `drop_inner`, `delete_inner`, `rollup::Taken`.
- **Limits.** One machine. Nothing of gates 3a to 6 is built. The bench numbers are from throw-away indexes with 1 to 19 segments, one thread, no deletes, no `upsert`, no merge that changes the order of documents; they have rule 2 and a gap of 4,096. The reference into the log, the spool, the dirty mark, the rebuild, the rule of the unchanged text, the resolver, the reservation of the reader budget, `Within` and the search with patterns are from reading and reasoning: no line of them has run. The scratch tests of section 17 are the only code run for this document.
