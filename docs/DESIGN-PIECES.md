# Design: keep a repeated piece of text once, in the real store (ANU-72). Version 4, for build step 3

**Status: DESIGN of build step 3 (pointers). Nothing of step 3 is built.** Date: 2026-12-01. Base: `main` at `cecfdc3`. One machine.

| Step | What | Status |
|---|---|---|
| Build step 1 | The file format of schema 10, with nothing in it | **In the store** (F56, D80 to D82) |
| Build step 2 | The cut, every piece own, behind the test switch `testing::CUT_TEXTS` | **In the store**, timed (F58, D84 to D88) |
| Bench steps 1e, 1f | Stitches; one stitch for the first seam; small repeats stay own | **Measured and timed in the bench** (F57, F59, D83, D89) |
| Build step 3, gates 1 and 2 | Schema 11, the gap of 64 with its guard, the helpers; the exact scan search behind the test switch `testing::SCAN_SEARCH` | **In the store** (F60, D90 to D96). Not timed |
| Build step 3, gates 3 to 6 | Pointers: this document | DESIGN |

**The old texts** are in git. Version 3: `git show 4671f4f:docs/DESIGN-PIECES.md`. Version 2: `git show d14c920:docs/DESIGN-PIECES.md`.

**Why version 4.** A second model reviewed version 3 and blocked it (8 findings, 4 other claims). Ten decisions were then made (2026-12-01, by the main session of the project: Anurag leaves the technical decisions to it). The largest: no commit inside a log record, no adoption, no hand-over of an owner. Every hard case is solved by one rule: at an ordinary commit, the trace and hour is written again from its committed documents and the new writes.

**The review of version 4 (2026-12-01, a second model, with scratch tests): gates 1 and 2 may be built. Gates 3 and 4 are BLOCKED.** All 12 items of the first review are closed in the design (two with a condition). Seven new findings, which version 5 must answer before gate 3:

| # | Finding | Certain? |
|---|---|---|
| 1 | Writing the held writes hour by hour can delete a pending document that must stay: `upsert(s, hour 1)` then `write(s, hour 0)`; today's upsert delete has no hour (`store.rs`, the delete of an upsert). The plan must be made over the whole trace, with the deletes before the final adds | Certain, shown with a scratch test |
| 2 | A short phrase misses a stitch that is in a segment which owns no piece (a span with pointers only): the source segments are chosen by their OWNED numbers. The bench chooses by owned OR pointer ranges (`one.rs`) | Certain, shown with a scratch test |
| 3 | The memory bound of the held writes is false: `uncommitted_bytes` does not count error text and the overhead of a prepared document; one oversized batch is accepted; replay does not go through the limit | Certain from the accounting |
| 4 | "At most two rebuilds" has no end: an upsert of a span id with two live copies always rebuilds, also in an hour that is PLAIN | Certain, a contradiction in the text |
| 5 | Writing by trace and hour undoes the time order of an import (D53): segments then cover the same time | The reorder is certain; the cost is not measured |
| 6 | "Each document is read once" in a rebuild is not supported: an owner that was read and released is needed again by the next pointer | Certain cost gap |
| 7 | The 64 MB budget of the reader has no rule for state that a running query still holds, and the fallback "scan Y" does not give the answers of X | Suspicion |

Also asked: gate 3 is too large (split: staging and emission with all pieces own; pointers with a conservative rebuild and exact reads; then "an unchanged text keeps its part"); a test of a filtered export whose owner has no matching row; and the reviewer's simpler way: do not hold EVERY write in memory; a rebuild needs only a copy of the pending writes of its trace and hour that can be read back (the write log by reference, or a spool where there is no log).

A number here is **measured** (a file in `results/` or a FINDINGS section is next to it), **run** (a scratch test of this document, section 17), an **estimate** (the method is next to it), or **OPEN**. Every claim about the code names the file and the function that was read.

## The findings of the review, and what version 4 does

| # | Finding | What version 4 does | The test that proves it (section 12) |
|---|---|---|---|
| 1 | A forced commit can publish two states with one `wal_seq` | **No commit inside a record.** A write is kept in memory until the next ordinary commit; all piece decisions are made there (3.2). A commit always holds whole records | `a_batch_with_a_pointer_another_trace_and_an_owner_update` in the crash test, killed between the two commits; again with two hard cases in one batch |
| 2 | Adoption can delete a live copy of the adopter | **No adoption.** A rebuild reads every live document of the trace and hour by document, not by span id, and writes each again (3.7) | `two_copies_of_one_span_id_survive_a_rebuild` |
| 3 | Table entries can go while the span facts stay; then a pointer names nothing | No entry is ever removed for room: a full table stops learning (3.4). An old own number with no entry is "not known": rebuild (3.7) | `an_upsert_after_the_table_is_full_or_gone` |
| 4 | The search references are not exact for all text modes | `prefix` and `contains` take today's patterns (`contains.rs`). The scan search has no word filter and runs today's query on the whole text. Tokens at one position stay separate (6.4 to 6.6) | `pointer_only_refund_policy`, `escape_variants_at_one_position` |
| 5 | Seam upkeep is skipped for own-only texts; old numbers in a new order break I3 | **A changed text gets fresh numbers**, so the own pieces of a text always follow each other. The seam rule runs for every cut text (3.5) | `an_own_only_text_in_a_new_order` |
| 6 | Column headers do not give the range of owned numbers | The range comes from one pass over the column: the largest END of a run (6.7) | `a_long_live_run_and_a_dead_run_with_a_larger_start` |
| 7 | The memory limits are not limits for a store | One byte budget for the reader state of a store; a bound for the owner cache of a search; a table that never grows over its limit, also inside one batch (section 11) | `many_segments_under_one_budget`, `one_batch_over_the_table_limit` |
| 8 | The preview fallback does not give one document for a row | A stored preview whenever a pointer starts inside the first 200 characters, in the same gate as the pointers (5.3) | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| a | Privacy: "no file" is too wide with S3 | The scope is today's scope, said exactly (section 8) | `the_bytes_are_gone_after_a_purge` with pieces on |
| b | The regex limit counts all patterns of a field query | The same count, in the same order, with the same early end (6.5) | `the_limit_counts_all_patterns` |
| c | A hash does not prove equal bytes | Identity is the hash and the length, and the document says so with the chance. Bytes are compared when they are in memory (3.3) | `an_equal_hash_is_not_an_equal_piece` |
| d | The bench search has `u32` piece numbers | `u64` everywhere (6.3) | `piece_numbers_above_u32` |

**What the review found sound, and version 4 keeps:** tables for one trace and owners for one hour (the floor hour, negative times too: `started_at.div_euclid(HOUR_MS)`, as `whole_hour` in `store.rs`); a change of `trace_id` is another span; the bytes of a piece never change, so a dead owner is valid evidence for a search; Tantivy keeps the positions of a value given as tokens; the count shortcut of one word; merges and `cluster_by_trace` break the order of piece numbers.

## What cannot work in the real store as the bench has it (kept from version 3)

| # | The bench said | What the code says | What this design does |
|---|---|---|---|
| 1 | "In a segment the piece numbers grow with the document number" (`bench/magpie/src/pieces/one.rs`, `Pass::find`) | A merge puts its segments one after the other in the order of TIME (`crates/core/src/merge.rs`, `CappedMerges::order`; Tantivy 0.27 `src/indexer/merger.rs`, `get_doc_id_from_concatenated_data`). `cluster_by_trace` sorts by trace id. A text that an `upsert` keeps puts old numbers into a new document | The reader checks each segment once; if not in order, it finds an owner among the spans of the trace (6.7) |
| 2 | One stitch, in the first span with the seam; the set of stitched seams is in memory only | An `upsert` can replace that span | Invariant I3; a span that owns the second piece of a seam always has the stitch; the facts of a span name the stitches it made first; a lost stitch that another span needs is a hard case (3.7) |
| 3 | The reader state is made once for the whole index; `Ctx::pointed_owner` depends on other segments (`join.rs`) | A store gets a segment every 500 ms | The state of a segment comes from that segment alone. `pointed_owner` is not built (6.7) |
| 4 | A phrase alone is timed | The bench makes the whole answer of a segment first and holds one lock for a search | Risks 2 and 3 (section 14) |

## Summary

1. A text of 256 bytes or more is cut into pieces of about 1 KB. A new piece stays in its span. A piece that an earlier span of the same trace and hour holds is a pointer. No piece documents. (Kept.)
2. **Three invariants** say what a correct store is: I1 pieces, I2 words, I3 seams (1.5).
3. **Schema 11**: schema 10, plus the stitches (`x_in`, `x_out`) and a stored preview (`pv_in`, `pv_out`). A text with no pointer has no recipe column. The gap is 64 positions, with a guard for the query and the size limit of today.
4. **A write waits in memory until the ordinary commit.** There the writer thread makes every decision for a trace and hour in one pass, in the order of the log (3.2, 3.5).
5. **A changed text gets fresh piece numbers. A text that did not change keeps its part of the document**, numbers and all (3.6). So the common pattern (a span written at its start and again at its end with the same input) costs no other document.
6. **A hard case is any write after which the three invariants cannot be proved from memory.** Its trace and hour is written again in the same commit: the same pass, from an empty table, with the committed documents in front (3.7). Not known always means rebuild.
7. **Identity of a piece is a 128-bit hash and the length.** Bytes are compared when the owner's bytes are in memory (3.3).
8. **Reads**: `get_trace` reads no other document; `get_span` and `export` read owners; a preview of 200 characters or fewer reads one document for a row.
9. **Search**: an exact scan search first (today's query on the whole text of every span with a pointer). Then the fast search, which must give the same answers on the same store.
10. **Limits**: one byte budget for the reader state, with the scan search as the way out; a table that stops learning at its limit.
11. **Build**: six gates. The store is correct with pieces on after each.

**The three biggest risks.** (1) A write is held until the commit: more memory in a bulk load, and the index work of a commit moves into the commit. (2) The rebuild writes a whole trace and hour again: its rate is not measured. (3) A phrase next to a filter that picks few spans can cost more than today.

---

## 0. Words used

- **Piece**, **own piece**, **pointer**, **owner**, **recipe**, **run**: as before. A recipe is the numbers of all pieces of one text, in order.
- **Glued pair**: two pieces whose numbers follow each other (n, n+1) and that are next to each other in the own text of one span.
- **Seam**: two pieces that follow each other in a recipe and are not a glued pair.
- **Stitch**: the words of the 8 positions before a seam and the 8 after it, with positions, not stored.
- **Table**: the writer's memory of one trace and hour: hash of a piece to its number.
- **Hour** of a span: `started_at.div_euclid(3,600,000)`.
- **W**: the words fields `w_in`, `w_out`.
- **Held write**: a write that the writer thread took and has not yet given to the index.
- **The pass**: the work of one commit for one trace and hour.
- **Hard case**: a write after which I1 to I3 cannot be proved from memory.
- **Rebuild**: the pass from an empty table, over the committed documents of the trace and hour and its held writes.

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
| S1 again, `upsert` at its end | input = A B C, output = G | The input did not change: it keeps 1, 2, 3. The output is new: G [7]. The old document goes. S2 and S3 are not touched, and nothing is rebuilt |

A phrase of 5 words over the end of C and the start of D is found in the stitch of S2. S2 is an answer. S3 is found by the list `r_piece = 4` and its recipe (3 right before 4).

### 1.3 The cut (code: `crates/core/src/cut.rs`, `Cutter`; in the store since step 2)

1. **End bytes.** The bytes after the last word, at most 256, are taken off (`words_end`).
2. **A known end piece first.** NOT in the store, and not in step 3 (decision of 2026-12-01). In the bench only.
3. **Cut by content.** A gear hash; from 256 bytes on, a cut where the top 10 bits are zero; forced at 8,192 bytes.
4. **Move the cut forward to a safe border** where the piece has 8 positions or more.

- **C1** and **C2**: measured on 2,169,737 spans (`results/pieces-1d-TABLES.md` section 7), tested in `cut.rs`.
- **The cut depends on the text alone.** The rule "an unchanged text keeps its part" (3.6) and the rebuild need that.
- **What rule 2 is worth, measured** in the first bench step (`results/pieces-real-TABLES.md`, section 7): 0.73 points of raw on `heavy`, 0.40 on `real-lmcache`, 0.47 on the full history, 0.05 on `real-swe-smith`. The numbers of F59 are WITH rule 2: a store without it is larger by about that much (**estimate**: another index shape). To measure in gate 3.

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

Source: F59, `results/pieces-1f-TABLES.md` section 1. Throw-away indexes, not a store. **The store will differ** in known ways: no rule 2 (larger); the stored previews (larger, 5.3); no recipe for a text with no pointer (smaller); the gap of 64 (smaller: 0.56 points on `real-swe-smith`, measured, 2.3). The real sizes are the first result of gate 3.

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
- Version 3 had two more columns (`s_in`, `s_out`: which seams have a stitch) for the writer after a restart. Version 4 does not need them: after a restart the writer does not look; it rebuilds (3.7). The reader gets the two pieces of a stitch from the slot and the recipe, as the bench does.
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

`Store::add` (`store.rs`): `normalize`, `settle_cost`, the mask (`Mask::span`), the log record, then `prepare_spans`. The cut and the hash see masked text only (D77).

### 3.2 The threads, and the held writes

| Where | Today (step 2 with the test switch) | Step 3, for a store that has or makes pieces |
|---|---|---|
| Caller's thread, `prepare_spans`, `Fields::to_doc` | validate, `SpanFact::of`, the cut, the values | validate, `SpanFact::of`, the cut (one tokenizer pass), a hash of each piece and of each text. `to_doc` leaves a cut text out of the document |
| Writer thread, `Writer::apply` | the trace number, the piece numbers, the delete of an `upsert`, `add_document` | the trace number, the facts, the counters, as today. **The write is put into `PendingTrace::held`. No delete and no document goes to the index** |
| Writer thread, `Writer::commit_inner`, at its start | | **The pass** for each trace and hour with held writes (3.5): the table, the values, W, the stitches, the deletes, `add_document` |
| Tantivy's indexing thread | tokenizes all text, between two commits | tokenizes own text and W, while the pass runs |

- **Why held.** A rebuild must write the new writes of the trace and hour again, and a document that is in Tantivy's buffer cannot be read back. Anurag's decision 1 forbids a commit inside a record. So the writes of a commit stay in memory until its pass. Then every decision has the whole commit in front of it.
- **The order.** `prepare_spans` runs before `submit` takes the log's lock: nothing on the caller's thread may depend on another span. The pass takes the held writes of a trace in the order of the queue, which is the order of the log. A replay makes the same decisions.
- **Several writes of one span id in one commit.** Only what is left counts: an `upsert` takes away every held write of that id before it; a `write` adds one. A version that a later `upsert` of the same commit replaces is never given to the index. (The facts are handled in `apply` as today: `Facts::take`.)
- **`delete_trace`** puts a new `PendingTrace { reset: true }` in place (`apply`): the held writes before it go with the old one.
- **A commit holds whole records.** `commit_inner` takes `self.applied_seq`; every write up to that record is in `held` and goes through the pass of this commit. So the forced commit of version 3 is gone, and with it finding 1.
- **A store with no piece and the option off** (`next_piece` is 0) runs today's `apply`. Nothing is held.
- **What it costs**: 3.10 and risk 1.

### 3.3 The identity of a piece

**A piece is known by a hash of 128 bits and its length. This is identity by chance, not by proof.**

- The hash: two SipHash values of the standard library (`RandomState`), with keys made at `open`, kept in memory only. The input: the hour, the length, the bytes. The caller's thread makes it.
- **A table hit compares the bytes when the owner's bytes are in memory**: the owner is a held write of this commit. A hit with other bytes is not a hit: the piece is own, gets a fresh number, and is not put in the table (the place is taken). It is counted.
- **When the owner is a committed document, the hash is trusted**, also for a document that a rebuild reads (a rebuild has one document in memory at a time). A compare would read a stored document for each pointer.
- **The chance** that two unequal pieces of one length have one hash: 2^-128, if the two values act as random numbers (an **assumption**: SipHash is a keyed function, and the keys never leave the process). For a table at its limit of 65,536 pieces: at most 2^-97 (n² / 2^129). For 10^12 such tables: under 10^-17 (**estimate**).
- **The test hook stays**: `testing::PIECE_HASH` gives two unequal pieces one hash. In one commit they must stay two pieces. Over two commits the second span points to the first piece: the test writes this down, so that a change of the rule shows.
- Also a hash of each cut text (over its piece hashes and its end bytes), for 3.6.

### 3.4 The table

In `Facts` (`store.rs`): one table for each hour of the trace that has a cut text.

| Part | What it holds | Bytes |
|---|---|---|
| An entry | hash (16), number (8), length (4), flags (1): POINTED, GLUED | 32 |
| The index of the entries by hash | places (as `Big::places`) | about 6 |
| `stitched` | the seams that have a stitch: (x, y) to one flag: RELIED | about 30 |
| On `SpanFact` | one pointer more. Behind it, for each cut text: its hash (16), its first own number (8), its count of own pieces (4); and the seams this span made the first stitch for (16 each) | 8 for each span; about 32 for each cut text |

All byte numbers: **estimates** from the structs. To measure with a test like `cache_memory`.

- POINTED: a pointer was made from this entry. RELIED: a later span has this seam and made no stitch. GLUED: this piece and the next number are a glued pair. **The two first flags only ever say "rebuild".** No piece changes its owner but in a rebuild.
- **A table has one of three states.** WHOLE: it knows every live piece of the trace and hour (a trace that is new, or after a rebuild). SINCE: it knows every piece made since it started, and older pieces exist (a trace that was not in the cache). PLAIN: this trace and hour makes no pointer (3.7).
- **The piece part of a span fact is known or not known.** Known: the pass or a rebuild set it. Not known: the fact was read back from the index (`committed_facts` in `trace.rs` reads columns; it has no hash of a text). Not known is never guessed (3.7, row 3).
- **What is in a table is exact.** An entry is made when its piece is made and is never read back from the index one by one. A flag is set when its fact happens.
- **The limit is hard: 65,536 entries for a trace.** At the limit the table stops learning: a later new piece is own and is not put in. The table keeps the piece number at which it stopped. An own number at or above it has no entry and no pointer: that is known, not guessed. Nothing is removed for room, in a commit or in one batch (finding 7). The same for `stitched`: at 65,536 seams it stops, and every later seam gets a stitch in its own span.

| Event | Code read | What happens to the table |
|---|---|---|
| The pass of a commit | `commit_inner`: the cached facts are taken there (`self.cache.take`) and put back (`self.cache.put`) | The table goes with the facts |
| `delete_trace` | `apply`: a new `PendingTrace { reset: true }`; `commit_inner` then makes the facts new (`Facts::default()`) | The tables go with the old facts |
| `delete_traces` | `delete.rs`: `self.cache.forget_nums` | Goes with the facts |
| `drop_before` | `drop_inner`: `self.cache.forget_before(cutoff)` | Goes with the facts of every trace that starts before the cutoff |
| A commit fails | `Writer::forget`; the store then refuses every write (`Shared::failed`) | The whole cache goes |
| A trace leaves the cache | `FactCache::shrink` | Its tables go with it |
| `open`, `repair`, replay | | No table |

### 3.5 The pass: one trace and hour in one commit

In `commit_inner`, before the summaries and before the first of the two commits. An error stops the commit before anything is committed.

1. **What is left** of the held writes of the hour (3.2), in the order of the queue.
2. **The plan**, in memory, nothing goes to the index yet. For each write:
   a. An `upsert`: its old version (3.6). A text that did not change keeps its part. A hard case (3.7): the plan is thrown away and the hour is rebuilt. Else the entries of each old text that is changed or gone are taken out of the table, and the seams it made the first stitch for out of `stitched`, BEFORE the new text is planned: a new text must never point to a piece of the version it replaces.
   b. For each cut text that is new or changed, for each piece by its hash: no entry: **new**. An entry: a **pointer**; the entry gets POINTED.
   c. The copy rule: a run of pointers under 512 bytes, in a text that has other pieces, becomes own. A second time of one piece in one text is a pointer to the span itself.
   d. Numbers: the own pieces of the text (new pieces and copies) get numbers that follow each other, from `Writer::next_piece`. New pieces go into the table; copies do not.
   e. **For every cut text, also one with no pointer**: the glued pairs and the seams. Two pieces that follow each other in the text are glued when both are own here and next to each other (their numbers then follow each other): the first gets GLUED. A pair of two pointers is glued when the table says GLUED for the first and the second is the next number. Every other pair is a seam.
   f. A seam (x, y) gets a stitch here when y is own here, or when `stitched` does not have (x, y) (this span is then the first, and its facts say so), or when `stitched` stopped learning. Else the entry gets RELIED.
   g. For a text with a pointer: one tokenizer pass for W (I2), the words of the stitches, and the stored preview (5.3).
3. **Give it to the index**: for an `upsert` that may replace a committed document, the delete of today (the terms `trace_id` and `span_id`); then `add_document` for each planned document.
4. The facts of the spans get their piece part (3.4).

A text with no pointer costs no tokenizer pass on the writer thread.

### 3.6 A text that did not change keeps its part of the document

**This is the one refinement of the rule "an upsert gives fresh numbers".** Without it the common pattern is a hard case each time: a parent span is written at its start, its children point to its input, the parent is written again at its end with the same input. Its pieces would get fresh numbers and every child would point to nothing.

The rule, for an `upsert` of a span whose old version is one committed document, in the same hour, with its facts in memory and their piece part known (3.4). A text of the new version **keeps its part** when all of this holds:
1. its hash is the hash of that text of the old version (so every byte is equal, and the cut is the same);
2. the table has every piece of it, and the plan of 3.5 (b to f), run with "a piece whose entry has a number of the old own run is own", gives the old own run again: the same count, and for each own piece with an entry, the same number at the same place.

Then the new document gets, for that text, the same own numbers, the same recipe and the same stitches. (The seams this span made the first stitch for are taken out of `stitched` before the plan and come back in step f, with their RELIED flag.) Every other text of the span is new or changed: fresh numbers.

**Why this keeps I1 to I3.** For that text the piece fields of the new document are the piece fields of the old one. The old document goes and the new one comes in one commit. So every pointer to its pieces has its one live owner (I1), W is made from the same text and the same pointers (I2), and every glued pair and every stitch is there as before (I3). No other document is read or written.

**Why it is not "the same numbers for kept pieces".** Anurag's example of a refinement was: the new version owns every old piece that is still in its text, with fresh numbers only for what is new. Rejected: then the own numbers of one text need not follow each other, a pair that was glued can come apart, and a pair of old numbers in a new order is a seam with no stitch. That is finding 5. Here a text keeps all of its part or none of it. A piece never keeps a number on its own. The own numbers of every text follow each other, always, and the seam rule (3.5 e, f) is one rule for every text. A text in a new order is a changed text: fresh numbers.

**Against the four findings.** 1: no commit is made for it; it is decided in the pass. 2: no other document is touched; and with two live copies of the span id the rule is off (3.7). 3: it needs a table entry for every piece under the old number; a missing entry makes the text "changed", and then "not known" (3.7). 5: above.

**Why the hash of the text, and not only the entries**: a copy (3.5 c) has no entry of its own. Two texts that differ only in a copy would pass the check of the entries, and a number would name two different byte strings.

### 3.7 The hard cases, and the rebuild

**A hard case is a write after which I1 to I3 cannot be proved from what is in memory.** Not known always means rebuild.

| # | The write | What memory must prove, else rebuild |
|---|---|---|
| 1 | An `upsert` whose old version has a text that is changed, gone, or in another hour | For each own number of that old text: an entry (or the number is at or above the place where the table stopped), and it is not POINTED. For each seam the old version made the first stitch for: not RELIED |
| 2 | An `upsert` of a span id with two or more live copies | Never proved: rebuild |
| 3 | An `upsert` of a span whose piece part the writer does not have: it did not write or rebuild the old version while the trace was in the cache (after a restart, an eviction, a trace too big for the cache) | **Read only what is needed**, from the last commit. The columns of the old version: no value in `p_in`, `p_out`, `r_in`, `r_out`: a plain replace. A value in `r_in` or `r_out` (it has a pointer, so it can have a stitch that another span needs): rebuild. Own pieces only: one look in the word list of `r_piece` of each segment for a term inside its own run. None: nothing points to it: a plain replace with fresh numbers. One (also of a dead document): rebuild |
| 4 | An old own number below the stop place with no entry | Never proved: rebuild |
| 5 | A new span (`write`, or an `upsert` of an id that is not there) | Always proved: a new document changes no other. In a trace that was not in the cache it starts a SINCE table |

In row 3 no held write of this commit can point to a piece of the old version: a pointer is only made from a table entry, and the table has none for it. So the last commit is the whole truth there.

`delete_trace`, `delete_traces` and `drop_before` are not hard cases: owner, pointers and stitches go together (1.4). No call deletes one span.

**The rebuild of a trace and hour**, in the pass of the same commit:
1. **Read every live document** of the trace that starts in the hour, from the last commit (`Writer::view`): the term `trace_id`, each document by its address, the time from the column. By document, not by span id: two live copies of one id are two documents. Each is read whole, through its owners (section 5); all its owners are among these documents.
2. **The list**: these documents in the order of the index; without every copy of a span id that an `upsert` of this commit replaces; then the held writes of the hour that are left, in the order of the queue.
3. **Delete** every document of the trace in the hour: one delete of "the term `trace_id` and `started_at` in the hour". Tantivy applies a delete to every document with a lower operation number. **Run** (section 17): this delete kills a document of the last commit and one added before it in the same commit, and not one added after it, and not one of another trace or hour.
4. **The pass from an empty table** over the list: fresh numbers, a new deduplication. A document read from the index is cut and hashed on the writer thread (the cut needs the text alone, 1.3).
5. The table is WHOLE. The facts of every span of the hour get their piece part again. The facts themselves do not change: the summary and the saved sums of a span that was only written again must not move.
6. **A second rebuild of the same trace and hour while its table lives makes it PLAIN**: every piece own, no table, no pointer again while the facts of the trace are in the cache. So one trace and hour costs at most two rebuilds for each life of its table.

- One function does the plain pass and the rebuild: the pass, with another start.
- **A trace with more spans than `trace_cache_spans`** has no table that lives. Its tables are PLAIN from the first commit that sees it so large: it makes no pointer, and a rebuild writes it with every piece own. After that every one of its documents is own-only and nothing points to it, so row 3 never asks for a rebuild again.
- **With the option off**, a rebuild writes every span of the hour whole, as a store with no pieces does (no cut).
- The fields of a document that is written again go through `from_doc` and `to_doc`, with the exact costs as the export writes them (`Export::line`). The round trip is the one of export and import (D53).
- A rebuild counts: `testing::WORK` gets "hard cases" (one number for each row of the table above), "trace hours rebuilt", "documents written by a rebuild", "trace hours made plain", "texts kept".

### 3.8 A miss

- A new span of a trace that is not in the cache: a SINCE table. Its repeats of older pieces are stored once more. **OPEN**: the bytes (gate 6).
- An `upsert`: row 3 above. After a rebuild the table is WHOLE and the facts have their piece part.
- So after a restart a trace and hour is rebuilt once, at the first `upsert` of a span that has a pointer or that another span points to. An `upsert` of a span that nobody points to costs one look in a word list. **OPEN**: the counts (4.3).

### 3.9 The write log, commits, `next_piece`

- A log record holds the whole span (`wal.rs`, `Op::Spans`). Nothing about pieces is in the log or in the traces index. `Undo`, `repair`, `finish_drop`, `finish_delete`, `finish_spans` get no new case.
- Everything of pieces is in the span index, and one store commit is one Tantivy commit of it.

### 3.10 The byte counts and the memory of held writes

| Count | With pieces | Why |
|---|---|---|
| Queue (`prepare_spans`: text + error + 4,096) | plus 24 bytes for each piece | |
| `uncommitted_bytes` (`apply`: text + `FACT_BYTES` + previews) | **no change** | It now counts the held writes. A commit comes at `max_queued_bytes` of them, as often as today |
| `Writer::text_bytes` (the merge limit, D42) | no change | A segment is finished at the same number of spans as today |

- **Memory.** Today a write that the writer thread took is in Tantivy's buffer, which goes to disk when it is full. With pieces it stays in memory until the commit: at most `max_queued_bytes` (256 MB by default) more in a bulk load. With a commit each 500 ms it is half a second of traffic. **Not measured** (risk 1).
- **The commit takes longer**: the documents of the commit are given to the index inside it. Tantivy's indexing thread works while the pass runs, and the callers fill the queue meanwhile. **Not measured.**
- If one of the two is over its stop rule (gate 3): on paper first, (a) read the held writes back from the write log where the store has one, or (b) give the documents to the index in `apply` and keep only a copy for a rebuild.

### 3.11 Merges

A recipe holds numbers of the store, never document numbers. A merge keeps the order of the values of a number column (F48). Owner and pointer can be in two segments for ever. `CappedMerges` needs to know nothing. A merge does not keep piece numbers in the order of the documents.

## 4. The cases, the four sequences of the review, and the cost of the rule

### 4.1 Every case

| Case | What the pass does | Rebuild? |
|---|---|---|
| A span written again with the same input and a new output | The input keeps its part; the output is new | No |
| A span whose output grows, and nothing points to the old output | Fresh numbers for the output; the old entries go | No |
| An owner's text changed, a span points to a lost piece | Hard case 1 | Yes |
| The span with the first stitch of a seam changed its text, a later span needs the stitch | Hard case 1 | Yes |
| A span moves to another hour | The old hour: as a text that is gone (hard case 1). The new hour: a new span | Only when the old hour needs it |
| A pointer span replaced, it owns nothing that is pointed to | Fresh numbers | No |
| A span id written twice with `write` | Two documents; the second points to the first | No |
| An `upsert` of a span id with two copies | Hard case 2 | Yes |
| Two versions of one span in one commit | Only the last is given to the index | As the last one |
| `delete_trace`, then new spans of the trace in one commit | The held writes before it go; the trace starts again, table WHOLE | No |
| `delete_traces` (D46); a drop by hour (D40) | No code change: whole traces, whole hours | No |
| An `upsert` after a restart, the old version has a pointer or is pointed to | Hard case 3 | Yes, once for the trace and hour |
| An `upsert` after a restart, the old version owns pieces that nothing points to | Hard case 3: one look in the word list of `r_piece` | No |
| The option is off, the store has pieces | No new span is cut. An `upsert` is checked as above (no text is kept: nothing is hashed); a rebuild writes every span of the hour whole | As above |
| A purge (`purge_deleted`) | Segments with dead documents are written again | No |
| A big trace (`Big`) | The facts are found by span id, the entries by number | As above |
| A trace with more spans than `trace_cache_spans` | Never in the cache. PLAIN: no pointer. An `upsert` is hard case 3 | Once for each hour that still has pointers; then never |
| The import (`upsert`, time order; D53) | New traces: no old version, no read. A second import over a store: hard case 3 once for each trace and hour | The second import: yes |

### 4.2 The four sequences of the review

1. **Finding 1.** Owner O (piece A) is committed at record N. One `upsert` batch, record N+1: a new span B with A in its text, a new span Z of another trace, a new version of O without A. Version 4: `apply` holds the three writes. At the next commit the pass of O's trace and hour plans B (a pointer to A; A gets POINTED), then O: its text changed and A is POINTED: hard case 1. The plan goes. The rebuild reads O, takes O's old copy out, and writes B and the new O from an empty table: B owns A. Z is written in its own pass. One commit, with the payload of record N+1 in both indexes. A kill between the two commits leaves the traces index at N+1 and the span index at N: `open` repairs it as today (`trace_seq > span_seq`), and the replay holds and writes the batch again. No state exists that has B or Z under the number N. **Left of it:** nothing; no commit is made inside a record.
2. **Finding 2.** O owns A. `write` two times for (t, b): B1 with A and U, B2 with V. Commit. `upsert` O without A. Version 4: A is POINTED: rebuild. Step 1 reads three documents: O, B1, B2. Step 2 takes out the copies of O's id only. B1 and B2 are both written again, each with all its fields. **Left of it:** an `upsert` of b itself still replaces both copies; that is what `upsert` does today (`Facts::take`, the delete by the two terms).
3. **Finding 3.** The review's sequence needs an entry that goes for room while the facts stay. Version 4 removes no entry for room. Three ways are left to have facts and no entry, and each is covered: the table stopped learning before the piece was made (the number is at or above the stop place: known as not pointed); the trace left the cache (the facts go too: hard case 3); a bug (hard case 4). **Left of it:** the rule "no entry below the stop place means rebuild", and its test.
4. **Finding 5.** An owner with [A1, B2] is written again with [B, A]. Its text changed: fresh numbers [B3, A4], glued (3, 4). Step e runs for this text though it has no pointer. If a span points to 1 or 2: rebuild. A later span with A then B has the pair (4, 3): a seam, and it makes the stitch (it is the first). **Left of it:** nothing; old numbers never stand in a new order.

### 4.3 What the rebuild rule costs

**The common agent pattern is not a hard case.** A parent written at its start, children that point to its input, the parent written again at its end with the same input and a new output: the input keeps its part (3.6), the output had no old text. In the live scenario of the bench every span is written two times just so: the start version has the input and no output, the end version the same input and the output (`bench/magpie/src/main.rs`, `to_span_v`). **Estimate from the rule: 0 hard cases there.** Not measured.

**What is a hard case in real traffic** (to count, not known): a span whose text changes between two writes while another span points to it (a stream that a child quotes; an input that the client edits); the first `upsert` of each trace and hour after a restart or after the trace left the cache; a span id written two times and then replaced.

**To measure in gate 3**, with `pieces` on:

| Run | What is counted |
|---|---|
| `PIECES=1 bench/magpie/run.sh small zstd9-b1048576 live` | upserts; texts kept; hard cases by row of 3.7; trace hours rebuilt; documents written by a rebuild; the largest rebuild; trace hours made plain |
| `magpie-stress updates` | the same, and the commit time with and without a rebuild in it |
| `magpie-stress soak` | the same over hours, with evictions |
| The same live run with one close and reopen in its middle | the rebuilds after a restart |
| `bench/import/run.sh` two times on one store | the rebuilds of a second import |

**Stop rule.** In the live scenario and in `updates`: more than 5% more span documents given to the index than without the rebuilds (documents written by a rebuild / upserts above 0.05), or a commit that takes more than two times as long with its rebuilds: stop, and design a faster path on paper first.

**The faster paths, in the order to think about them** (none is designed):
1. A rebuild leaves a document with no pointer as it is (it needs nobody, and after the rebuild nobody needs it). Fewer documents written; one more copy of its pieces.
2. A text that starts with its old text keeps the part that is equal. The own numbers of a text are then two runs: the seam rule must be shown again for it.

**The worst case, from the rule:** one rebuild writes every document of one trace and hour, and reads each once. One trace and hour is rebuilt at most two times for each life of its table (3.7, step 6). A table lives as long as the facts of its trace are in the cache. A trace that leaves the cache and comes back can be rebuilt once more for each time it comes back: **to count in `soak`**.

## 5. Reads through owners

### 5.1 One helper

`Fields::text` and `Fields::text_start` (`span.rs`, D87) take a document, its segment, and a finder of owners.

- No `r_in` value: the values of the field in order, then the end bytes. As today.
- Else, for each number of the recipe: own (in the run of `p_in`): the value at that place. A pointer: from its owner.
- **Finding owners.** In each segment whose `started_at` range covers the hour of the span: the list of the term `trace_id`; for each live document, the runs of `p_in` and `p_out`. Columns only. Then the owner documents that are needed are read, in doc store order, and only the values that are needed are copied out (a reader of chosen values, as `ParentOf` in `export.rs`).
- A piece with no live owner is an **error** ("the store is damaged"), never a shorter text.

### 5.2 Each read call

| Call | Today (code read) | With pieces | Other documents read |
|---|---|---|---|
| `get_trace` (`query.rs`) | every stored document of the trace | The same documents. Every owner is one of them | **None** |
| `get_span` (`export.rs`) | one stored document | The document and its owners, with a store reader that keeps a few blocks (`doc_cache_blocks`) | **Measured** in the bench, step 1d (`results/pieces-1d-TABLES.md` section 4): median 0 to 2, 99th percentile up to 90. Blocks unpacked: **OPEN** (gate 3) |
| `trace_spans` | columns, and the parent id (`ParentOf`) | No change | None |
| `export` | a segment is opened at its earliest start and dropped after its last span (`Export::next_row`) | Owners are looked for in every segment the export holds, opened or waiting. A segment is let go only after the export has passed the end of the hour of its last span. A cache of own pieces by number, 64 MB | **Not measured** |
| `search_query` with `preview_chars` up to 200 | one stored document for each row (D73) | **One stored document for each row** (5.3) | None |
| `search_query` with more than 200 | one whole stored document for each row | The owners of the pieces that hold the characters asked for | Counted (`testing::PREVIEW_READS` gets a third number) |
| `find_traces`, `find_sessions`, `get_session` with previews up to 200 | from the summaries (D71) | No change: `SpanFact::of` takes the previews from the whole span | None |
| The same with more than 200 | one stored span for each text that is longer than the kept part (`trace_texts`, `stored_texts` in `query.rs`) | That span and the owners of the pieces asked for | Counted |
| The writer's `stored_texts` (`commit_inner`: a preview of 200 characters of an old span) | one stored document | One stored document (5.3) | None |
| The writer's rebuild (3.7) | | Every document of the trace and hour | Counted |

### 5.3 The stored preview (in gate 3, with the pointers)

**Rule: when a pointer piece starts inside the first 200 characters of a text (`KEPT_PREVIEW_CHARS`), the span stores those 200 characters in `pv_in` / `pv_out`.** Not only when the text starts with a pointer: a text of Han characters can start with an own piece of fewer than 150 characters and go on with a pointer (the fixture is there: `tests/pieces.rs`, `han_with_an_early_cut`).

- `text_start` for 200 characters or fewer: from `pv_*` when it is there; else the own values hold them. So a page of 50 rows reads 50 stored documents, as today (2.9 to 6.2 ms, D74), on every data set.
- **The bytes: to count in gate 3** with `disk::parts`, on all seven data sets. It is stored only (no index). The same start repeats in the block of a trace, so it packs well. **Estimate of the most it can be**: 200 characters for each text with a pointer, before compression: 271,853 such texts on `small` (`results/pieces-1f-small.json`), so under 4.8% of raw before zstd. Stop rule: more than 0.3 points of raw on a data set: look at that data set before gate 4.

## 6. Search in the store

`Store::build` (`query.rs`) makes one Tantivy query that gives span documents. That stays.

### 6.1 What `build` makes for `text`

| The text | No segment has an `r_piece` term | Gate 3 (pointers, no fast search) | From gate 4 |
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

| Part | What |
|---|---|
| A | The plain match in the own text of X (`input`, `output`) |
| B | A match of A in a span of a segment Y, inside pieces `lo ..= hi` of one own run with no gap between them: the spans of X in the list `r_piece = lo` whose recipe names the run |
| C | A phrase of 9 positions or fewer over a seam: the match of its words in a slot of `x_in` / `x_out` of Y. The slot and the recipe give (x, y). The span with the stitch is an answer. The spans of X in the list `r_piece = y` whose recipe has x right before y are answers |
| D | A phrase of 10 positions or more: the spans of X with every word in the own text or in W and a pointer, that are not in A or B, are tested against their recipes; the pieces are read in the text of their owners (`Pass::field`, `walk`, `side`). Needs the owner of a piece by its number (6.7) |

- Y: X itself, and each segment whose owned numbers overlap the numbers X points to (6.7).
- **Why A, B, C are all answers for 9 positions or fewer.** A middle piece has 8 positions or more (C2), so such a phrase lies in one piece or over one border. In one piece: A for the owner, B for the pointers. Over a border: a glued pair gives A and B; else it is a seam, and I3 gives a live stitch. A span with the seam points to y, or owns y and has the stitch itself.
- **Each word at each place is a requirement of its own.** The tokenizer can give several words at one position (the variants of a JSON escape). Today each is a term of the phrase at that offset (`PhraseQuery::new_with_offset`). The store's match keeps the list of (offset, word) as it is; words are not joined by position.
- Every document read in another segment can be dead: sound (1.5). An answer is checked by the collector.
- The memory of one search is one cell for each segment, not one lock. The owners a search keeps are bounded (section 11).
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

Three uses: (1) the search of gate 3; (2) the reference of the fast search in the model test (`testing::SCAN_SEARCH`): the same store, the same queries, the same answers; (3) the way out for a segment whose reader state does not fit the budget (6.7). It reads a stored span for each span with a pointer: counted (`testing::WORK`).

One limit of the reference: the word limit of 6.5 is per segment today; a small index in memory has fewer words. A query that is refused for the limit is compared by its error, not by its answer.

### 6.7 The reader state of a segment

| Part | Made from | Bytes |
|---|---|---|
| The range of the numbers its spans own | **one pass over `p_in`, `p_out`: the smallest start and the largest END of a run** (a column value is a coded run, `cut::runs`; the header's largest value is not the largest end) | 16 |
| Are its own numbers in the order of its documents | the same pass | 1 |
| The range of the numbers its spans point to | the first and the last term of `r_piece` | 16 |
| Has W, has stitches, for each text field | "the word list is not empty" | 4 |
| The pieces its spans point to: one bit for each number of that range | one walk of the word list of `r_piece` | the range / 8. **Measured** in the bench: 15 to 131 KB for a data set (F57) |
| The words that only its words field has, for each text field | one look-up for each word of the words field | **Measured** in the bench: 0 to 0.19% of raw (`results/pieces-1f-rough-words-<data>.json`); up to 125,706 of 264,688 words on `real-swe-smith` (F59) |

- **A function of one segment**, made once, when a text query first needs the part. Nothing is done at a commit or in `on_commit`.
- **One byte budget for the reader state of a store: 64 MB** (a constant; an option when someone needs it). Over it, the state of the segment used longest ago goes; it is made again when asked for. **A part that does not fit the budget alone is not made: that segment is searched by the scan search** (6.6), exact and slow, and counted. No answer is lost to memory.
- **What it costs to make: OPEN.** To measure on the 10 M store: the first phrase after a merge.
- **Deleted documents**: the state counts them. A bit can say "maybe": time, never an answer.
- **The owner of a piece by its number** (D of 6.3): numbers in order: a binary search in the column. Not in order: among the spans of the trace of the span that is tested (the term `trace_id`, then `p_in` / `p_out`), once for each trace of a search. A text that an `upsert` keeps puts old numbers into a new document, so the common pattern of 4.3 gives such segments. **Not measured.**
- **Read-only stores and the S3 reader**: the same state, from the files of the segment. On S3 a walk of a word list is a range read: **not measured**.

### 6.8 Lists, aggregates

- **Lists that stop early** (D36): the same collector. The answer of a segment needs the stitches and the plain matches of the segments Y: with segments in time order, its neighbours. Kept for the search.
- **Aggregates with a text filter**: `GroupSum` over the same query; on the search threads each segment has its own cell.
- A text condition never goes into `delete_query` (no searcher there). Today none does.
- An export with a text filter keeps the whole searcher (the query holds it).

## 7. Crash safety

- **Every commit is an ordinary commit of whole records.** The pass adds and deletes documents of the span index inside one Tantivy commit. A crash before the span commit leaves the span index at the commit before: `remove_unfinished` deletes the files, and `repair` takes the traces commit back if it was made.
- **The log** keeps whole spans, masked. A replay sends each record through `prepare_spans` and `apply` (held again), then `open` commits: the pass runs.
- **Claim: after a replay I1 to I3 hold and every text reads back equal. Owners and numbers can differ from the run that crashed.** At the last commit C the invariants hold. Nothing of the crashed run after C is in the index. The replay starts with no table. The pass then proves each write or rebuilds: a new span makes new pieces (a SINCE table); an `upsert` of a span with a cut text is hard case 3. So the result is a correct store.
- **`next_piece`** is in the payload of every commit of both indexes (`payload`); `open` reads it from the span index (`span_sizes`). The numbers the crashed run gave after C were never committed.
- **A rebuild that is cut by a crash** is inside one commit: all or nothing.
- **A held write is not lost by a crash more than today**: it is in the log from `submit` on (with `Durability::None` there is no log, and what is not committed is lost, as today).
- **An error in the pass** (a read fails in a rebuild) fails the commit before the traces commit. The store then refuses every write (`Shared::failed`), as for any failed commit. A reopen replays the log.

## 8. Privacy and masking

**Masking (D77).** `Mask::span` runs in `Store::add` before the log record and before the cut. The pieces, the hashes, W, the stitches, the stored previews and the held writes are masked text. No new write path.

**Deletes: the scope is today's scope, no wider and no narrower.**

| Place | Today (`Store::purge_deleted`, `store/delete.rs`) | With pieces |
|---|---|---|
| The local files of the store | After `purge_deleted` returns `segments_with_deleted` 0, no file holds a document deleted before the call. Three limits: files are unlinked, not overwritten; a read-only store in another process and a running query hold old files for a moment; copies outside the folder are not touched | **The same.** Every piece, pointer, stitch, word of W and stored preview is a field of a span document of one trace, in the same segment files. A piece is never shared between two traces. No new file kind |
| Objects on S3 | Old objects stay until no kept manifest names them and `gc_grace` has passed (30 minutes by default; `crates/s3/src/writer.rs`, `gc`) | The same |
| The block cache of an S3 reader (`crates/s3/src/reader.rs`: blocks on local disk, with a byte limit) | Old blocks stay until they are the ones used longest ago | The same |
| The memory of the writer | | The table: hashes and numbers, no text. Held writes: until the commit. Both go with a delete of the trace |
| The memory of a reader | | The words of a segment (6.7): they go with the segment |

**Pieces add no place where the text of a deleted user can stay.** The proof is the test that reads every local file: `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`), with pieces on and the cases of 12.3. It says nothing about S3 and reader caches, with or without pieces.

An old version that an `upsert` replaced, and the old documents of a rebuild, stay in their segments as dead documents until a merge or a purge, as a replaced span does today.

## 9. The switch

- **`Options::pieces: bool`, default false, per open.** It says if this writer makes pointers. Not a part of the file format (D69). The value can change between two opens.
- **`next_piece > 0` says "this store has pieces".** Then reads, searches and the rules of 3.7 handle them, with the option on or off. Off: no new span is cut, nothing is hashed, and a rebuild writes every span of the hour whole.
- **`testing::CUT_TEXTS` and `MAGPIE_TESTING_CUT_TEXTS` go away in gate 3.** The library reads no environment variable. `magpie-stress` gets `--pieces` and gives it to its children; `bench/magpie/run.sh` gets `PIECES=1`; Node and Python have the option (`bindings/node/src/lib.rs`, `bindings/python/src/lib.rs`); the server gets a flag `--pieces`.
- **The whole test suites with every store making pointers**: a cargo feature `pieces-default` that makes `Options::default().pieces` true. **A release must refuse it**: the two release workflows (`node-release.yml`, `python-release.yml`) and the publish check of the crate get a step that fails when the built library says the feature is on; `ci.yml` has a job that proves the step fails with the feature. (As `planted-bugs` in `crates/server/Cargo.toml`: never in a release.)

## 10. S3 mode and read-only stores

- The new fields are in the same segment files. The manifest, the lease, the cleanup and the upload (D61 to D65) do not change.
- A read-only store (D26, `Follow`, `Pinned`) sees both indexes at one commit. Every commit is an ordinary one, so the two checks of "the same `wal_seq`" (`Commits::note`, `Follow`) mean what they mean today.
- A read of one span can read ranges of other segments; a phrase reads the lists of `r_piece` and of the stitches. On a cold store that is more requests: **not measured**.
- A rebuild reads from the writer's local disk.

## 11. Memory: every bound

| What | The bound | When it is reached |
|---|---|---|
| The table of a trace | 65,536 entries and 65,536 stitched seams (about 2.5 MB and 2 MB, **estimate**) | It stops learning: later pieces are own. Nothing is removed. Also inside one batch |
| All tables | A piece and a stitch count as an eighth of a span against `trace_cache_spans` (500,000) in `FactCache` | The trace used longest ago leaves the cache, with its facts and tables |
| The piece part of a span fact | about 32 bytes for each cut text, 16 for each first stitch (**estimate**) | Goes with the fact |
| Held writes | `max_queued_bytes`, through `uncommitted_bytes` | A commit |
| The queue | plus 24 bytes for each piece | As today |
| A rebuild | one span at a time, the table of the hour, the planned documents of the held writes | |
| The reader state of a store | 64 MB | 6.7: the oldest state goes; a part that does not fit: the scan search |
| The owners that one search keeps (D of 6.3, the stitches of the segments Y) | 16 MB for a search | The entries used longest ago go and are made again when asked for |
| The export's cache of own pieces | 64 MB | The pieces used longest ago go |

A bound that is reached costs time or space, never an answer and never knowledge that a later `upsert` needs: a table that stopped learning still says which numbers have no pointer (3.4).

## 12. The tests that make it done

### 12.1 The model test (`crates/core/tests/model.rs`)

The reference of the answers (`matches`, `phrase_in`, `State`) knows nothing of pieces and does not change. With `pieces` on every answer must be the answer of today. After every commit and every reopen:

1. **Texts**: `get_trace`, `get_span` and `export` against `State`.
2. **I1, I2, I3** from a test-only list of the index (`testing::pieces_of`: for every live span and text field the recipe, the own run, the slots with a stitch, the words of W; made by reading the index, not the table).
3. **The fast search against the scan search** (from gate 4): each text query of the case two times on the same store, the same answers.
4. **Floors**: a store that makes no pointer passes 1 to 3. A seed fails under a floor of: pointer pieces, stitches, texts kept, hard cases of each row of 3.7, rebuilds, trace hours made plain.

The shapes the generator must make, with a count printed and a floor:
- a text that starts with an earlier text of the trace; the same block twice in one text; the input of one span as the output of another; a run of repeats under 512 bytes;
- a pointer text whose W is empty; a text of pointers only;
- a phrase inside an own run, inside a pointer piece, over a glued pair, over a seam with its stitch in this span and in an earlier span, over a gap, of 10 positions or more over two seams;
- an `upsert` with the same input and a new output (the parent pattern); with a changed text that nothing points to; with a changed text that a span points to; with its pieces in a new order; in another hour;
- an `upsert` of the span with the first stitch, with and without the seam in the new text;
- two versions of a span in one commit; a pointer, another trace and the owner's update in one batch;
- a span id written twice with `write`, then a rebuild of its hour, then an `upsert` of the id;
- `delete_trace` and then new spans of the trace in one commit;
- a trace over two hours with the same text in both; a drop that cuts it; negative times;
- a reopen between an owner and its pointers; after a reopen an `upsert` of a span that nothing points to (no rebuild) and of one that is pointed to (a rebuild); a reopen with the option off, then upserts;
- big traces (`testing::BIG_TRACE_SPANS` at 1, 6, 256); `indexing_threads` 4; a small table limit (`testing::TABLE_LIMIT`);
- merges that change the order of the documents; dead owners with no merge;
- pair scripts, Han and JSON escapes next to a cut.

### 12.2 The tests the review asked for, by name

| Test | Where | What it does |
|---|---|---|
| `a_batch_with_a_pointer_another_trace_and_an_owner_update` | `magpie-stress crash`, and a child-process test as `crash_between_the_two_commits` | The batch of finding 1, killed between the two commits (`ABORT_BETWEEN_COMMITS`). After the reopen: spans, summaries, saved sums, sessions, a read-only open, and the commit points that `on_commit` got before the kill. Again with two hard cases in one batch |
| `two_copies_of_one_span_id_survive_a_rebuild` | `tests/pieces.rs` | Finding 2: the two documents, all their fields, the sums, the owned pieces; after a reopen; after a purge |
| `an_upsert_after_the_table_is_full_or_gone` | `tests/pieces.rs` | Finding 3 with a small table limit: H0 with an owner and a pointer, then many pieces in H1, then the owner again unchanged, and changed. Also with a reopen in place of the limit. I1 and the exact text of the pointer span |
| `pointer_only_refund_policy` | `tests/pieces.rs`, both searches | `contains("fund pol")` and `prefix("ref")` find it; `prefix("fund")` does not |
| `escape_variants_at_one_position` | `tests/pieces.rs`, both searches | A query with a JSON escape against today's query on a store that cut nothing |
| `an_own_only_text_in_a_new_order` | `tests/pieces.rs` | Finding 5: I3 at once; then a span that names the pieces; phrases over the border |
| `a_long_live_run_and_a_dead_run_with_a_larger_start` | `tests/pieces.rs` | Finding 6, with a pointer to the end of the long run in another segment |
| `many_segments_under_one_budget` | `tests/pieces.rs` | Finding 7: many segments, a small budget (`testing::STATE_BUDGET`): the bytes stay under it and every answer is right |
| `one_batch_over_the_table_limit` | `tests/pieces.rs` | Finding 7: one batch with more pieces than the limit; then upserts of spans from before and after the stop place |
| `fifty_rows_with_an_own_han_start_and_a_pointer` | `tests/previews.rs` | Finding 8: 50 stored documents read for the page (`PREVIEW_READS`) |
| `the_limit_counts_all_patterns` | `tests/pieces.rs` | Patterns that are under the limit one by one and over it together; a pattern twice; an empty pattern before a large one |
| `an_equal_hash_is_not_an_equal_piece` | `tests/pieces.rs` | The hook: in one commit two pieces; over two commits the written-down behaviour; unequal lengths: two pieces |
| `piece_numbers_above_u32` | `tests/pieces.rs` | A store whose `next_piece` starts above `u32::MAX` (a test hook): the writes, the reads, every search kind |
| `a_hole_of_63_64_65` | `tests/pieces.rs`, `testdata/query-examples.json` | 63 left out: answered, no match over a gap. 64 and 65: refused. As a phrase, as `contains` and as `prefix` |
| `long_words_on_both_sides_of_a_seam` | `tests/pieces.rs` | A word too long to index ends one own run and starts the next: no phrase crosses; the fast and the scan search agree |
| `a_release_refuses_the_test_feature` | CI | The step of section 9 fails with `pieces-default` |

### 12.3 Privacy and masking

`the_bytes_are_gone_after_a_purge` with `pieces` on. The secret is: in an own piece; in a piece that other spans point to; at a cut; in a piece of an old version that an `upsert` replaced; in a document that a rebuild wrote again and its old copy; a word only in W; a word only in a stitch; in a stored preview. After the delete, `purge_deleted` returns `segments_with_deleted` 0.

`nothing_private_reaches_the_store` (`tests/mask.rs`) with `pieces` on: the same places. The planted bugs of `results/planted-bugs-anu46.jsonl` again, and one new: the cut runs before the mask.

### 12.4 The others

`testdata/query-examples.json` through Node, Python and the server with `pieces` on. `bench/magpie/run.sh dev zstd9-b1048576` and `... live` with `PIECES=1`. `tests/previews.rs`, `tests/export.rs`. `magpie-stress crash --pieces` (disk, os, `--big-from 2`), `bigtrace`, `bigtrace-work`. S3: `S3_TESTS=require cargo test --release -p magpie-server --test s3` with `pieces` on, and `s3-planted.sh`.

## 13. The build order: six gates

After each gate every test is green, `Options::pieces` is off by default, and **a store with pieces on is correct**. Planted bugs go into `results/planted-bugs-anu72-step3.jsonl`; after a change of the generator, plant them again. A timed run is on a quiet machine, on AC power, back to back.

### Gate 1. Schema 11 and helpers. No pointer, no change of behaviour

- **Built**: schema 11 (four fields). The gap of 64, the guard, the size limit as its own number. The hash of a piece and of a text, with the hook. `testing::pieces_of`. The feature `pieces-default` and the release check. A unit test that a value given as tokens keeps its positions in a store field.
- **Tests**: all of today's, with the test switch off and on. `a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam` (on hand-made documents), `a_release_refuses_the_test_feature`.
- **Planted bugs**: the guard counts positions that are not distinct; the guard allows 64; the size limit follows the gap; the hash has no length; the hash has no hour.
- **Measured**: the store bytes of `small` and `heavy` against `main` (the four empty fields). Timed: `bench/magpie/run.sh small zstd9-b1048576` against `main`.
- **Stop rule**: a load or a query more than 5% slower, or a store more than 0.1 point larger.
- **Built (2026-12-01, F60, D90 to D92, D95).** Schema 11, the gap of 64 and the guard, the size limit as its own number, `cut::PieceHasher` with the hook `testing::PIECE_HASH`, `testing::pieces_of`, the feature `pieces-default` with `.github/release-check.sh`, the test of a value given as tokens. The store is 0.0008 points larger on `small` and 0.046 on `dev` (3 MB of raw). 12 planted bugs, all caught. **Not timed**: `results/anu72-step3/timed.sh`. What differs: the hasher is not called by the write path (no table yet); `an_equal_hash_is_not_an_equal_piece` is there in its form for the helper (`cut::tests::the_identity_of_a_piece`); a cut text still has `r_in` (2.2 is not built); the bytes are of `small` and `dev`; the feature also turns the cut switch on; the crate has no publish workflow, so its check is the mode `--manifests` of the script.

### Gate 2. The scan search, every piece still own

- **Built**: the scan search (6.6), behind `testing::SCAN_SEARCH`. With the switch on EVERY span with a cut text is a candidate, so the scan answers alone. Step 2's test switch still makes the cut texts.
- **Tests**: every text query of the model test two times, today's search and the scan search: the same answers, for each mode and for `errorText`. `pointer_only_refund_policy` and `escape_variants_at_one_position` in their form with no pointer.
- **Planted bugs**: the scan drops the end bytes; it joins two values with a space; it takes the analyzer of the field for the query; `prefix` is run as `contains`; a candidate is left out when a query word is not in its word list.
- **Measured**: nothing timed. The count of stored spans read.
- **Stop rule**: one answer that differs from today's: stop.
- **Built (2026-12-01, F60, D93, D94, D96).** `crates/core/src/scan.rs`, behind `testing::SCAN_SEARCH`. No answer differed: the model test asks every text query two times (about 5,000 text conditions in `model_cut`, of them about 2,700 with a scan that read a stored span), the whole core suite, the server, the packages, the benchmark answers and the crash test ran with the scan on, and the 11 queries of the count on `small` (914,622 cut texts) agree. 13 planted bugs, all caught. What differs: the count of what the scan read is for each store (`testing::scan_read`), not in `testing::WORK`; the bugs "drops the end bytes" and "joins two values with a space" change no answer and are caught only by that count; one small index (a batch) takes the texts of a segment that fit in 4 MB together, not one text: a text that would pass 4 MB closes the batch before it, and a text over 4 MB is a batch alone (the rule of version 7, 6.7 point 5; the first code closed a batch after the text that reached 4 MB, a second review found it, test `scan_batches_are_closed_by_text_bytes`); the scan reads no dead document.

### Gate 3. Pointers, with the rebuild rule, the reads and the stored preview

- **Built**: `Options::pieces` is real; the test switch and the variable go. The held writes and the pass (3.2, 3.5). The table (3.4). The copy rule, W, the stitches. "An unchanged text keeps its part" (3.6). The hard cases and the rebuild (3.7). The reads through owners (5.1, 5.2). The stored preview (5.3). The search: today's query on the own text OR the scan search over the spans with a pointer.
- **Tests**: 12.1 (checks 1, 2, 4), every test of 12.2 that needs no fast search, 12.3, 12.4.
- **Planted bugs**:

| # | Bug | Caught by |
|---|---|---|
| 1 | A text that did not change gets fresh numbers and no rebuild | model, I1 |
| 2 | A changed text keeps the numbers of the pieces it still has | model, I3; `an_own_only_text_in_a_new_order` |
| 3 | POINTED is not set for a pointer of the same commit | model, I1 |
| 4 | A text is kept when only its entries agree (no hash of the text) | a test with two texts that differ in a copy |
| 5 | A span that moves to another hour keeps its part | model, with a drop |
| 6 | The table outlives `delete_trace` | model |
| 7 | An `upsert` on a miss is taken as a new span | model with a reopen; crash test |
| 8 | A rebuild reads one document for each span id | `two_copies_of_one_span_id_survive_a_rebuild` |
| 9 | A rebuild leaves out the held writes of the hour | model |
| 10 | The delete of a rebuild is given after its documents | model |
| 11 | A rebuild moves the saved sums or the summary | model (sums) |
| 12 | A missing entry below the stop place is taken as "no pointer" | `an_upsert_after_the_table_is_full_or_gone` |
| 13 | The table grows over its limit inside one batch | `one_batch_over_the_table_limit` |
| 14 | A version that a later `upsert` of the same commit replaces is given to the index | model (two versions in one commit) |
| 15 | No gap between two own runs | model (a phrase over a gap) |
| 16 | W has all words, or only those of the first pointer | model, I2 |
| 17 | A span that owns the second piece of a seam makes no stitch when one is in the table | model, I3 |
| 18 | The seam rule is skipped for a text with no pointer | model, I3 (GLUED is then never set) |
| 19 | A read takes a deleted document as the owner | model, after an `upsert` with no merge |
| 20 | The export lets a segment go before its hour is passed | `tests/export.rs` |
| 21 | The preview is stored only when the text starts with a pointer | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| 22 | A table hit in the same commit does not compare bytes | `an_equal_hash_is_not_an_equal_piece` |
| 23 | With the option off, a rebuild makes pointers | a test of its own |
| 24 | `r_in` is left out for a text with a pointer to the span itself | model, texts |
| 25 | On a miss the look in the word list of `r_piece` is left out: a span that is pointed to is replaced with fresh numbers | model with a reopen, I1 |
| 26 | A new text points to a piece of the version it replaces | `an_own_only_text_in_a_new_order`; model, I1 |

- **Measured**: the store bytes of all seven data sets from a real store, by field (`disk::parts`): the stored previews, the saving of 2.2, the cost of no rule 2. The counts of 4.3. Stored documents read for `get_span`; MB unpacked for the page of 50. Timed, pieces on against off: the load of `small`, `heavy`, `real-lmcache`, the live scenario, and the peak memory of each (`phys_footprint`).
- **Stop rules**: a text that does not read back, or an answer that differs: stop. The stop rule of 4.3. A load more than 20% slower or peak memory more than 25% up: 3.10 on paper before gate 4. A store larger than today on a data set where the bench is smaller: find the cause.

### Gate 4. The fast search

- **Built**: the reader state with its budget (6.7). `Word`, `PiecePhrase` (A, B, C, D), `Within`. The text condition last.
- **Tests**: check 3 of 12.1 on every seed. The rest of 12.2. Stores with: pointer texts with an empty W, dead owners, merges that change the order, a filter that picks few spans next to the text.
- **Planted bugs**: the 15 of step 1f and the 31 of step 1e where their rule is in the store's code. New: a dead document is given as an answer; the state of a merged segment says "in order" when it is not; the largest end of a run is taken from the column header; a segment Y is left out; the bits of a new segment are not made; `Within` has letters before a `prefix`; two words at one position are joined into one requirement; a piece number is cut to 32 bits; a part over the budget is dropped with no scan.
- **Measured (timed)**: the kinds of F59 on a store, with segments in time order; each kind inside an AND with a trace id and with a time range of one hour; a count on the search threads; the first phrase after a merge on the 10 M store; the segments not in order after the live scenario.
- **Stop rule**: a kind more than 3 times today on real data: the option stays off where search matters, and a FINDINGS section says why. A phrase with a trace id more than 3 times today: design the search that tests the spans the filter gives, on paper first.

### Gate 5. `contains` and `prefix` with several words

- **Built**: 6.5.
- **Tests**: `INSIDE_KINDS` with pointers against the scan search; `inside_a_word_limit`; `the_limit_counts_all_patterns`; prefix that must not match; escape variants at one position.
- **Planted bugs**: the patterns are not opened on the stitch fields; the limit is counted for each pattern alone; a pattern that comes twice counts once; the first pattern is a whole word in a stitch.
- **Measured (timed)**: the kinds against today's `RegexPhraseQuery` on the seven data sets.
- **Stop rule**: as gate 4.

### Gate 6. Times, memory, and the default

Before the option can be the default, timed with `pieces` on against off, the same build, back to back: the load of all seven data sets and the live scenario; Q1 to Q8, Q12 to Q23 and every kind of gates 4 and 5 on a store; the page of 50 with previews, `get_span`, `get_trace`, `export`; an `upsert` load (a parent, its children, the parent again) in one commit and over several; a restart in the middle of a load, with the bytes lost to it; `bench/import/run.sh` two times; a 10 M span run of `magpie-scale` (`segments`, `delete --user user_0`, `retention`); `magpie-stress bigtrace` (one trace of 100,000 spans: `get_span`, a rebuild, the writer's work for a batch); peak memory of each load.

**Stop rules**: a load more than 20% slower on `real-wildchat`; a word search more than 1.2 times today's; any search kind more than 3 times today's on real data; peak memory of a load more than 25% up; "segments that cover one moment" above 1.0 on a 10 M store. Each one: the option stays off, and a FINDINGS section says why. Then FINDINGS, PLAN, PRODUCT, MARKET and `architecture.py`.

**After the default, one thing at a time, each measured in the bench first**: rule 2 of the cut; the copy rule by cost; one words list for a span (section 14).

## 14. Risks

| # | Risk | What would settle it |
|---|---|---|
| 1 | **Held writes**: up to `max_queued_bytes` more memory in a bulk load; the index work of a commit moves into the commit | Gate 3 times the loads and takes the peak memory. Over the stop rule: 3.10, (a) or (b), on paper first |
| 2 | **The rate and the size of rebuilds** in real traffic are not known | The counts of 4.3 in gate 3, with the stop rule and the three faster paths |
| 3 | **A phrase next to a filter that picks few spans**: `PiecePhrase` makes the whole answer of a segment first | Gate 4 times it. The text condition last ends it for whole segments |
| 4 | **The writer thread** does the table, the values and a tokenizer pass for each text with a pointer, now inside the commit | Gate 3, the loads; a profile of `real-lmcache`. If it is the slow thread: the pass for W and the stitches on a helper thread |
| 5 | **A very big trace**: one rebuild writes every document of its hour, in one commit, on the writer thread. A trace too big for the cache is PLAIN and is rebuilt at most once for each hour (3.7). A trace that leaves the cache and comes back again and again is rebuilt each time it comes back with a hard `upsert` | Gate 6: `bigtrace` (a rebuild of 100,000 spans: its time), `soak` (rebuilds for each eviction). If it shows: faster path 1 of 4.3 |
| 6 | **Bytes lost at a miss** | Gate 6: the restart run and the second import |
| 7 | **The owner by number** where the numbers are not in order: kept texts make that common | Gate 4 counts such segments. Then a short sorted list of only the documents that break the order |
| 8 | **The scan search as the way out** of a full budget is very slow | Gate 4 counts how often. If it is ever used on real data: a larger budget, as an option |
| 9 | **The first phrase after a big merge** pays the reader state | 6.7: measure; make it after the reload |
| 10 | **`indexing_threads` above 1**: owner and pointer of one commit in two segments | The model test with 4 threads |
| 11 | **S3 cold reads** touch more ranges | Count requests on a cold reader on `real-lmcache` |
| 12 | **The stored previews** cost bytes on the data sets with few repeats | Gate 3 counts them (5.3) |
| 13 | **Hash identity**: a wrong text with a chance under 10^-17 for 10^12 full tables, if the assumption of 3.3 holds | Stated. A wider hash costs 16 bytes for each entry |
| 14 | **Positions are 32 bits.** With a gap of 64 a text needs 67 million gaps to run out | The writer makes no pointer in a text once its positions pass 2^31. A unit test with a small limit |

**The words fields** (5.1% of raw on `small`, 6.6% on `heavy`; about 1 byte for each (span, word) entry, **counted** in version 3 from `results/pieces-1f-<data>.json`). A search through the pieces in place of W was measured: too slow for common words (F51, F52). Two ideas, each to measure in the bench before anything is built: a run of pointers that adds more to W than it saves stays own (the copy rule by cost); one words list for a span, not one for each text field (no query asks for the input alone; it makes the count of 6.2 weaker).

## 15. What is still open

| # | Open | Where it is settled |
|---|---|---|
| 1 | The memory and the commit time of held writes | Gate 3 |
| 2 | How often a write is a hard case; documents written by a rebuild | Gate 3 (4.3) |
| 3 | The bytes of the stored previews | Gate 3 |
| 4 | The real store bytes without rule 2, with the gap of 64 and with no recipe for an own text | Gate 3 |
| 5 | Blocks unpacked for `get_span` | Gate 3 |
| 6 | The cost of the reader state of a merged segment; segments not in order | Gate 4 |
| 7 | A phrase next to a filter; a count on the search threads | Gate 4 |
| 8 | `prefix`, and `contains` with several words: no time is measured anywhere | Gates 4, 5 |
| 9 | The count of a rare word (1.17 to 2.10 times today in the bench, F59) | Gate 4 |
| 10 | Very big traces and rebuilds | Gate 6 (risk 5) |
| 11 | Bytes lost at a miss; rebuilds after a restart | Gate 6 |
| 12 | S3: requests of a cold reader | Gate 6 |
| 13 | The budget of the reader state as an option of the store | When a store needs more than 64 MB |

## 16. Decisions for PLAN.md when this is built

- The three invariants are what "correct" means for pieces (1.5).
- A write is held until the ordinary commit; every piece decision is made in its pass; no commit is made inside a record (3.2).
- A changed text gets fresh numbers; a text that did not change keeps its part of the document; a piece never keeps a number on its own (3.6).
- A hard case is rebuilt in the same commit from the committed documents and the held writes; not known means rebuild; two rebuilds make a trace and hour plain (3.7).
- Identity of a piece is a 128-bit hash and the length; bytes are compared when they are in memory (3.3).
- The gap is 64 positions; a part with 64 positions or more left out between two words is refused; the size limit stays 4,096 (2.3). This changes D80 and D82.
- A stored preview whenever a pointer starts inside the first 200 characters (5.3).
- The scan search is the reference of the fast search and the way out of a full reader budget (6.6, 6.7).
- `Options::pieces` is per open and not a part of the format; `next_piece > 0` turns the handling of pieces on (section 9).

## 17. What was run for this document

Two scratch tests, on the code of `cecfdc3`, debug build, `cargo test -p magpiedb --test scratch_gap`. The file is not in the commit (a copy: `/tmp/magpie-v4-scratch/scratch_gap.rs`). It makes an index in memory with the store's schema (`internals::store_schema`) and the analyzer of the text fields (`internals::field_analyzer`).

| Test | What it does | Result |
|---|---|---|
| `a_phrase_crosses_a_gap_only_with_a_hole_of_the_gap` | A document with the values "alpha beta", an empty value, "gamma delta". For every count of left-out positions from 0 to GAP + 3 and every pair (a word before, a word after): a `PhraseQuery` and a `RegexPhraseQuery` with that offset. Then the same through the query tokenizer, with GAP - 1, GAP and GAP + 1 words too long to index between two words. Then a document with a word too long to index on both sides of the gap | **Passed with GAP = 4,096 (the code as it is) and with GAP = 64 (the constant changed for the run, then put back).** No match under GAP left-out positions. The first match at exactly GAP. Phrase and regex phrase gave the same count every time. The long words keep their positions in the query. With long words on both sides the first match is at GAP + 2 |
| `a_delete_by_trace_and_time_kills_only_what_came_before_it` | `delete_query` of "the term `trace_id` and `started_at` in one hour" between two adds of one commit | **Passed**: gone are the document of the last commit in that hour and the one added before the delete; still there are the document of the next hour, the one of another trace, and the one added after the delete |

Not run: any timed benchmark; any test of the product's suites; anything of step 3 (nothing of it is built).

## 18. Sources and limits

- **Measured**: F59 (bytes and times of step 1f), F58 (step 2 timed), F57, F48, F50 to F52, F54, F56; `results/pieces-1f-TABLES.md`, `results/pieces-1f-<data>.json`, `results/pieces-real-TABLES.md` section 7 (rule 2), `results/pieces-1d-TABLES.md` (documents read for a span); `docs/PLAN.md` D74 to D89.
- **The review**: the second review of version 3 (2026-12-01); its file and line numbers are of `d14c920`.
- **Read in the code for versions 3 and 4**: `crates/core/src/cut.rs`; `span.rs` (`schema`, `Fields::to_doc`, `number_pieces`, `text`, `text_start`, `from_doc`); `store.rs` (`Options`, `CommitInfo`, `PendingTrace`, `Facts`, `FactCache`, `testing`, `Prepared`, `Writer::number`, `apply`, `repair`, `forget`, `finish_drop`, `finish_spans`, `commit_inner`, `run`, `payload`, `span_sizes`, `whole_hour`, `Store::open`, `submit`, `add`, `prepare_spans`, `create_index`); `store/delete.rs` (`purge_deleted` and its three limits, `ByNum`, `forget_nums`); `trace.rs` (`SpanFact`, `FactColumns`, `committed_facts`); `query.rs` (`search_query`, `get_trace`, `build`, `tokenize`, `time_range`, `trace_texts`, `stored_texts`, `run`); `contains.rs`; `export.rs`; `tokenizer.rs` (`analyzer`, `field_analyzer`, `GAP`); `merge.rs` (`CappedMerges::order`, `compute_merge_candidates`); `lib.rs` (`internals`); `crates/s3/src/writer.rs` (`gc`, `gc_grace`), `crates/s3/src/reader.rs` (the block cache); `bench/magpie/src/main.rs` (`live`, `to_span_v`); `bench/magpie/src/pieces.rs`, `pieces/stay.rs`, `pieces/one.rs`, `pieces/join.rs`; `tests/pieces.rs` (`han_with_an_early_cut`); the release workflows.
- **Read in Tantivy 0.27.0**: `src/indexer/merger.rs`, `segment_manager.rs`, `segment_updater.rs` (the order of a merge); `src/collector/count_collector.rs`; `src/query/weight.rs`; `src/query/phrase_query/regex_phrase_weight.rs` (`phrase_scorer`: the limit); `src/postings/postings_writer.rs` (`POSITION_GAP`).
- **Not read again, taken from version 2**: `drop_inner`, `delete_inner`, `rollup::Taken`.
- **Limits.** One machine. Nothing of step 3 is built. The bench numbers are from throw-away indexes with 1 to 19 segments, one thread, no deletes, no `upsert`, no merge that changes the order of documents; they have rule 2 and a gap of 4,096. The held writes, the pass, the rule of the unchanged text, the rebuild, the look for a term inside a run in the word list of `r_piece`, the stored preview, `Within`, the search with patterns and the reader budget are from reading and reasoning: no line of them has run. The two scratch tests of section 17 are the only code run for this document.
